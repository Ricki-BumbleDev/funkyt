//! Writes the site into `dist/`: every page in every language, the page for paths that are none,
//! the static files, the bundle, the sitemap, `robots.txt`, `llms.txt` and the host's files, after
//! checking that every link leads somewhere.

use std::{
    collections::HashMap,
    fmt::Write as _,
    fs,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, bail};

use crate::{
    assets::{Assets, BASE, Mode},
    config::Host,
    html,
    project::{Listing, Page, Project},
    render::Frame,
};

pub const DIST: &str = "dist";
pub const STATIC: &str = "static";

/// A page as it is written: the URL it is served at, the file that serves it, and its HTML.
pub struct Rendered<'a> {
    pub page: &'a Page,
    pub locale: usize,
    /// None for the page that says a path is no page.
    pub url: Option<String>,
    pub file: PathBuf,
    pub html: String,
}

impl Project {
    pub fn localized(&self, locale: usize, path: &str) -> String {
        self.config().localized(locale, path)
    }

    /// Where the page for paths that are no page is, in a language.
    pub fn not_found_file(&self, locale: usize) -> PathBuf {
        let config = self.config();
        if config.locales.len() == 1 {
            PathBuf::from("404.html")
        } else {
            Path::new(&config.locales[locale].code).join("404.html")
        }
    }

    /// The pages a build writes, in their order.
    pub fn built_pages(&self) -> Vec<&Page> {
        let mut pages: Vec<&Page> = self.pages.iter().filter(|page| !page.dev_only()).collect();
        pages.sort_by(|a, b| {
            let order = |page: &Page| {
                page.front[0]
                    .get("order")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0)
            };
            order(a)
                .total_cmp(&order(b))
                .then_with(|| a.path.cmp(&b.path))
        });
        pages
    }
}

pub fn render_all<'a>(project: &'a Project, head: &str) -> anyhow::Result<Vec<Rendered<'a>>> {
    let frame = Frame { head, dev: false };
    let mut rendered = Vec::new();
    let mut failures = Vec::new();
    for page in project.built_pages() {
        for locale in 0..project.config().locales.len() {
            let url = page
                .path
                .as_deref()
                .map(|path| project.localized(locale, path));
            let file = match &url {
                Some(url) => file_of(url),
                None => project.not_found_file(locale),
            };
            match project.render(page, locale, &frame) {
                Ok(html) => rendered.push(Rendered {
                    page,
                    locale,
                    url,
                    file,
                    html,
                }),
                Err(error) => failures.push(format!(
                    "rendering {} in {}:\n{error:#}",
                    page.source.display(),
                    project.config().locales[locale].code
                )),
            }
        }
    }
    if !failures.is_empty() {
        bail!("{}", failures.join("\n\n"));
    }
    Ok(rendered)
}

/// Where a host finds a page: `/en/` in `en/index.html`, `/en/features` in `en/features.html`.
fn file_of(url: &str) -> PathBuf {
    let path = url.trim_start_matches('/');
    if path.is_empty() {
        return PathBuf::from("index.html");
    }
    match path.strip_suffix('/') {
        Some(folder) => Path::new(folder).join("index.html"),
        None => PathBuf::from(format!("{path}.html")),
    }
}

pub async fn build(project: &Project) -> anyhow::Result<()> {
    let root = &project.root;
    let config = project.config();
    let assets = Assets::bundle(root, config, Mode::Build).await?;
    let rendered = render_all(project, &assets.head(config, false))?;
    let statics = root.join(STATIC);
    check_links(project, &rendered, &|path| {
        is_file(&statics, path)
            || path
                .strip_prefix(BASE)
                .is_some_and(|asset| assets.files.contains_key(asset))
    })?;

    let dist = root.join(DIST);
    if dist.exists() {
        fs::remove_dir_all(&dist).context("emptying dist")?;
    }
    fs::create_dir_all(&dist)?;
    if statics.is_dir() {
        copy_dir(&statics, &dist)?;
    }
    let folder = dist.join(BASE.trim_matches('/'));
    for (name, bytes) in &assets.files {
        write(&folder.join(name), bytes)?;
    }
    for page in &rendered {
        write(&dist.join(&page.file), page.html.as_bytes())?;
    }
    if project.config().host == Some(Host::Netlify) {
        fs::write(dist.join("_redirects"), redirects(project))?;
        let own = fs::read_to_string(statics.join("_headers")).unwrap_or_default();
        fs::write(dist.join("_headers"), headers() + &own)?;
    }
    if !statics.join("robots.txt").exists() {
        fs::write(dist.join("robots.txt"), robots(project))?;
    }
    fs::write(dist.join("sitemap.xml"), sitemap(project, &rendered))?;
    if let Some(text) = llms(project, &rendered)? {
        fs::write(dist.join("llms.txt"), text)?;
    }

    println!(
        "Wrote {} to {DIST}/",
        pages_in_languages(rendered.len(), project.config().locales.len())
    );
    Ok(())
}

pub fn pages_in_languages(pages: usize, languages: usize) -> String {
    let plural = |count: usize, one: &str, other: &str| {
        format!("{count} {}", if count == 1 { one } else { other })
    };
    format!(
        "{} in {}",
        plural(pages, "page", "pages"),
        plural(languages, "language", "languages")
    )
}

fn write(file: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, bytes).with_context(|| format!("writing {}", file.display()))
}

/// Copies a folder's files, but not its hidden ones.
fn copy_dir(from: &Path, to: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)
                .with_context(|| format!("copying {}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Netlify's rules, which only apply where no file answers: a page without a language goes to
/// the visitor's, by the `nf_lang` cookie the runtime sets or else the browser's language, and a
/// path that is no page gets the page that says so, in its language.
fn redirects(project: &Project) -> String {
    let config = project.config();
    let locales = config.locales.len();
    let mut rules = String::new();
    if locales > 1 {
        for page in project.built_pages() {
            let Some(path) = &page.path else { continue };
            for (locale, it) in config.locales.iter().enumerate().skip(1) {
                let _ = writeln!(
                    rules,
                    "{path}  {}  302  Language={}",
                    project.localized(locale, path),
                    it.code
                );
            }
            let _ = writeln!(rules, "{path}  {}  302", project.localized(0, path));
        }
    }
    if project.not_found().is_some() {
        if locales > 1 {
            for (locale, it) in config.locales.iter().enumerate() {
                let _ = writeln!(
                    rules,
                    "/{}/*  /{}  404",
                    it.code,
                    project.not_found_file(locale).display()
                );
            }
            for (locale, it) in config.locales.iter().enumerate().skip(1) {
                let _ = writeln!(
                    rules,
                    "/*  /{}  404  Language={}",
                    project.not_found_file(locale).display(),
                    it.code
                );
            }
        }
        let _ = writeln!(rules, "/*  /{}  404", project.not_found_file(0).display());
    }
    rules
}

/// Every file name in the bundle carries a hash of its content, so browsers can keep it forever.
fn headers() -> String {
    format!("{BASE}*\n  Cache-Control: public, max-age=31536000, immutable\n")
}

fn robots(project: &Project) -> String {
    format!(
        "User-agent: *\nAllow: /\n\nSitemap: {}/sitemap.xml\n",
        project.config().origin
    )
}

/// Every page in every language, with what its `<head>` says about it: the languages it is in,
/// from `<link rel="alternate" hreflang="…">`, and the day it last changed, from
/// `article:modified_time` or else `article:published_time`.
fn sitemap(project: &Project, rendered: &[Rendered]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\" \
         xmlns:xhtml=\"http://www.w3.org/1999/xhtml\">\n",
    );
    let mut pages: Vec<&Rendered> = rendered.iter().filter(|it| it.url.is_some()).collect();
    pages.sort_by_key(|it| it.locale);
    for page in pages {
        let url = page.url.as_deref().unwrap_or_default();
        let _ = writeln!(
            xml,
            "  <url>\n    <loc>{}{}</loc>",
            project.config().origin,
            html::escaped(url)
        );
        if let Some(date) = last_changed(&page.html) {
            let _ = writeln!(xml, "    <lastmod>{date}</lastmod>");
        }
        for (language, href) in alternates(&page.html) {
            let _ = writeln!(
                xml,
                r#"    <xhtml:link rel="alternate" hreflang="{language}" href="{href}"/>"#
            );
        }
        xml.push_str("  </url>\n");
    }
    xml.push_str("</urlset>\n");
    xml
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let value = html::attributes(tag, name).into_iter().next()?;
    Some(html::escaped(&html::unescape(value)))
}

fn last_changed(html: &str) -> Option<String> {
    let metas = html::tags(html, "meta");
    ["article:modified_time", "article:published_time"]
        .iter()
        .find_map(|property| {
            let meta = metas
                .iter()
                .find(|meta| html::attributes(meta, "property").contains(property))?;
            attribute(meta, "content")
        })
}

fn alternates(html: &str) -> Vec<(String, String)> {
    html::tags(html, "link")
        .into_iter()
        .filter(|link| html::attributes(link, "rel").contains(&"alternate"))
        .filter_map(|link| Some((attribute(link, "hreflang")?, attribute(link, "href")?)))
        .collect()
}

/// What the site is and where to read more, for AI agents, after https://llmstxt.org: every page
/// in the default language, with the title and description its `<head>` states.
fn llms(project: &Project, rendered: &[Rendered]) -> anyhow::Result<Option<String>> {
    let config = project.config();
    let Some(llms) = &config.llms else {
        return Ok(None);
    };
    let head = |page: &Rendered| -> anyhow::Result<(String, Option<String>)> {
        let text =
            |start: &str, end: &str| html::between(&page.html, start, end).map(html::unescape);
        let title = text("<title>", "</title>")
            .with_context(|| format!("{} has no title", page.page.source.display()))?;
        let title = match &llms.title_suffix {
            Some(suffix) => title
                .strip_suffix(suffix.as_str())
                .unwrap_or(&title)
                .to_owned(),
            None => title,
        };
        let description =
            text(r#"<meta name="description" content=""#, "\"").filter(|it| !it.is_empty());
        Ok((title, description))
    };
    let defaults: Vec<&Rendered> = rendered
        .iter()
        .filter(|it| it.locale == 0 && it.url.is_some())
        .collect();

    let mut text = format!("# {}\n", config.name);
    if let Some(home) = defaults
        .iter()
        .find(|it| it.page.path.as_deref() == Some("/"))
        && let (_, Some(summary)) = head(home)?
    {
        let _ = write!(text, "\n> {summary}\n");
    }
    if let Some(note) = &llms.note {
        let _ = write!(text, "\n{note}\n");
    }
    for (section, listing) in [("Pages", Listing::Page), ("Optional", Listing::Optional)] {
        let mut lines = String::new();
        for page in &defaults {
            if page.page.path.as_deref() == Some("/") || page.page.listing()? != listing {
                continue;
            }
            let (title, description) = head(page)?;
            let url = format!(
                "{}{}",
                config.origin,
                page.url.as_deref().unwrap_or_default()
            );
            let _ = match description {
                Some(description) => writeln!(lines, "- [{title}]({url}): {description}"),
                None => writeln!(lines, "- [{title}]({url})"),
            };
        }
        if !lines.is_empty() {
            let _ = write!(text, "\n## {section}\n\n{lines}");
        }
    }
    Ok(Some(text))
}

/// Fails, naming each, unless every link and picture on the site's own origin leads to a page,
/// a file `exists` knows, or an element with the fragment's id.
pub fn check_links(
    project: &Project,
    rendered: &[Rendered],
    exists: &dyn Fn(&str) -> bool,
) -> anyhow::Result<()> {
    let pages: HashMap<&str, &str> = rendered
        .iter()
        .filter_map(|page| Some((page.url.as_deref()?, page.html.as_str())))
        .collect();
    let mut broken = Vec::new();
    for page in rendered {
        let from = match &page.url {
            Some(url) => url.clone(),
            None => format!("/{}", page.file.display()),
        };
        for target in [
            html::attributes(&page.html, "href"),
            html::attributes(&page.html, "src"),
        ]
        .concat()
        {
            let target = html::unescape(target);
            let (path, fragment) = target.split_once('#').unwrap_or((&target, ""));
            let path = path.split('?').next().unwrap_or(path);
            let html = if path.is_empty() {
                Some(page.html.as_str())
            } else if !path.starts_with('/') || path.starts_with("//") {
                continue;
            } else if let Some(html) = pages.get(path) {
                Some(*html)
            } else if project.page(path).is_some_and(|it| !it.dev_only()) || exists(path) {
                None
            } else {
                broken.push(format!("{from} links to {target}, which doesn't exist"));
                continue;
            };
            if let Some(html) = html.filter(|_| !fragment.is_empty())
                && !html.contains(&format!(r#" id="{fragment}""#))
            {
                broken.push(format!(
                    "{from} links to {target}, which has no #{fragment}"
                ));
            }
        }
    }
    if !broken.is_empty() {
        bail!("broken links:\n  {}", broken.join("\n  "));
    }
    Ok(())
}

/// Whether the site path names a file in the folder.
pub fn is_file(folder: &Path, path: &str) -> bool {
    let relative = Path::new(path.trim_start_matches('/'));
    relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        && folder.join(relative).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::project;

    const CONFIG: &str = "name = 'Shop'\norigin = 'https://shop.test'\nhost = 'netlify'\n[[locales]]\ncode = 'en'\nname = 'English'\n[[locales]]\ncode = 'de'\nname = 'Deutsch'\n[llms]\nnote = 'Also in German.'\ntitle_suffix = ' | Shop'\n";
    const LAYOUT: &str = "<html><head><title>{% block title %}{% endblock %}{% if page.path != '/' %} | Shop{% endif %}</title><meta name=\"description\" content=\"{% block description %}{% endblock %}\"></head><body>{% block body %}{% endblock %}</body></html>";

    fn site() -> tempfile::TempDir {
        project(&[
            ("funkyt.toml", CONFIG),
            ("locales/en.json", "{}"),
            ("locales/de.json", "{}"),
            ("templates/layout.html", LAYOUT),
            (
                "pages/index.html",
                "---\norder: 0\n---\n{% extends 'layout.html' %}{% block title %}Shop{% endblock %}{% block description %}A shop & more{% endblock %}{% block body %}<a href=\"{{ url('/features') }}#all\">F</a><a href=\"/features\">F</a><img src=\"/logo.svg\">{% endblock %}",
            ),
            (
                "pages/features.html",
                "---\norder: 1\n---\n{% extends 'layout.html' %}{% block title %}Features{% endblock %}{% block description %}All of them{% endblock %}{% block body %}<h2 id=\"all\">All</h2>{% endblock %}",
            ),
            (
                "pages/404.html",
                "{% extends 'layout.html' %}{% block body %}<a href=\"{{ url('/') }}\">Home</a>{% endblock %}",
            ),
            ("pages/card.html", "---\ndev: true\n---\n<p>card</p>"),
            (
                "templates/legal.html",
                "{% extends 'layout.html' %}{% block title %}{{ page.title }}{% endblock %}{% block body %}{{ page.content }}{% endblock %}",
            ),
            (
                "content/en/imprint.md",
                "---\ntitle: Imprint\nlayout: legal.html\nllms: optional\norder: 2\n---\nUs",
            ),
            (
                "content/de/imprint.md",
                "---\ntitle: Impressum\nlayout: legal.html\nllms: optional\norder: 2\n---\nWir",
            ),
            ("static/logo.svg", "<svg/>"),
        ])
    }

    #[test]
    fn every_page_in_every_language_but_the_dev_pages() {
        let dir = site();
        let project = Project::load(dir.path()).unwrap();
        let rendered = render_all(&project, "").unwrap();
        let files: Vec<String> = rendered
            .iter()
            .map(|it| it.file.display().to_string())
            .collect();
        assert_eq!(
            files,
            [
                "en/404.html",
                "de/404.html",
                "en/index.html",
                "de/index.html",
                "en/features.html",
                "de/features.html",
                "en/imprint.html",
                "de/imprint.html"
            ]
        );
        check_links(&project, &rendered, &|path| {
            is_file(&dir.path().join(STATIC), path)
        })
        .unwrap();

        assert_eq!(
            redirects(&project),
            "/  /de/  302  Language=de\n/  /en/  302\n/features  /de/features  302  Language=de\n/features  /en/features  302\n/imprint  /de/imprint  302  Language=de\n/imprint  /en/imprint  302\n/en/*  /en/404.html  404\n/de/*  /de/404.html  404\n/*  /de/404.html  404  Language=de\n/*  /en/404.html  404\n"
        );
        let xml = sitemap(&project, &rendered);
        assert!(xml.contains("  <url>\n    <loc>https://shop.test/en/</loc>\n  </url>\n  <url>\n    <loc>https://shop.test/en/features</loc>\n  </url>\n"), "{xml}");
        assert_eq!(xml.matches("<loc>").count(), 6);
        assert_eq!(
            llms(&project, &rendered).unwrap().unwrap(),
            "# Shop\n\n> A shop & more\n\nAlso in German.\n\n## Pages\n\n- [Features](https://shop.test/en/features): All of them\n\n## Optional\n\n- [Imprint](https://shop.test/en/imprint)\n"
        );
    }

    #[test]
    fn the_sitemap_repeats_what_the_heads_say() {
        let dir = site();
        fs::write(
            dir.path().join("pages/features.html"),
            r#"<link rel="canonical" href="https://shop.test/x">{% for other in locales %}<link rel="alternate" hreflang="{{ other.code }}" href="{{ absolute(url(page.path, locale=other.code)) }}">{% endfor %}<link rel="alternate" type="application/rss+xml" href="/feed"><meta property="article:published_time" content="2026-01-02">{% if locale.code == "de" %}<meta property="article:modified_time" content="2026-03-04">{% endif %}"#,
        )
        .unwrap();
        let project = Project::load(dir.path()).unwrap();
        let xml = sitemap(&project, &render_all(&project, "").unwrap());
        let entry = |code: &str, date: &str| {
            format!(
                r#"  <url>
    <loc>https://shop.test/{code}/features</loc>
    <lastmod>{date}</lastmod>
    <xhtml:link rel="alternate" hreflang="en" href="https://shop.test/en/features"/>
    <xhtml:link rel="alternate" hreflang="de" href="https://shop.test/de/features"/>
  </url>
"#
            )
        };
        assert!(xml.contains(&entry("en", "2026-01-02")), "{xml}");
        assert!(xml.contains(&entry("de", "2026-03-04")), "{xml}");
    }

    #[test]
    fn broken_links_fail() {
        let dir = site();
        fs::write(
            dir.path().join("pages/features.html"),
            "<a href=\"/en/#nope\">x</a><a href=\"/card\">x</a><img src=\"/missing.png\">",
        )
        .unwrap();
        let project = Project::load(dir.path()).unwrap();
        let rendered = render_all(&project, "").unwrap();
        let error = check_links(&project, &rendered, &|_| false)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("/en/features links to /en/#nope, which has no #nope"),
            "{error}"
        );
        assert!(
            error.contains("links to /card, which doesn't exist"),
            "{error}"
        );
        assert!(
            error.contains("links to /missing.png, which doesn't exist"),
            "{error}"
        );
    }

    #[test]
    fn files_of_pages() {
        assert_eq!(file_of("/en/"), PathBuf::from("en/index.html"));
        assert_eq!(file_of("/de/features"), PathBuf::from("de/features.html"));
        assert_eq!(file_of("/"), PathBuf::from("index.html"));
    }
}

//! A project as read from its folder: the config, the messages, the pages, the data and the
//! templates' environment.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, bail, ensure};
use serde_json::{Map, Value as Json};

use crate::{
    config::Config,
    i18n::I18n,
    icons::Icons,
    render::{self, Body},
};

pub struct Project {
    pub root: PathBuf,
    pub shared: Arc<Shared>,
    pub pages: Vec<Page>,
    pub data: Json,
    pub env: minijinja::Environment<'static>,
}

/// What the template functions need.
pub struct Shared {
    pub config: Config,
    pub i18n: I18n,
    pub icons: Icons,
}

/// A page in every language.
#[derive(Debug)]
pub struct Page {
    /// Its path after the language's prefix, like `/features`; None for the page that says a
    /// path is no page.
    pub path: Option<String>,
    /// The file it comes from, relative to the project.
    pub source: PathBuf,
    /// The template that renders it: the page itself, or a Markdown page's layout.
    pub template: String,
    /// Per language: its front matter.
    pub front: Vec<Map<String, Json>>,
    /// Per language: a Markdown page's body.
    pub content: Vec<Option<Body>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// Among the pages of `llms.txt`.
    Page,
    /// In its Optional section.
    Optional,
    /// Not in it.
    Skip,
}

impl Page {
    /// Only the dev server renders it, for `funkyt shoot` to photograph.
    pub fn dev_only(&self) -> bool {
        self.front[0].get("dev") == Some(&Json::Bool(true))
    }

    pub fn listing(&self) -> anyhow::Result<Listing> {
        Ok(match self.front[0].get("llms").and_then(Json::as_str) {
            None | Some("page") => Listing::Page,
            Some("optional") => Listing::Optional,
            Some("skip") => Listing::Skip,
            Some(other) => bail!(
                "{}: llms is {other}, which is none of page, optional and skip",
                self.source.display()
            ),
        })
    }

    pub fn is_not_found(&self) -> bool {
        self.path.is_none()
    }
}

impl Project {
    pub fn load(root: &Path) -> anyhow::Result<Self> {
        let config = Config::read(root)?;
        let i18n = I18n::load(root, &config)?;
        let icons = Icons::load(root)?;
        let shared = Arc::new(Shared {
            config,
            i18n,
            icons,
        });
        let pages = discover(root, &shared.config)?;
        let data = read_data(&root.join("data"))?;
        let env = render::environment(root, shared.clone());
        Ok(Self {
            root: root.to_path_buf(),
            shared,
            pages,
            data,
            env,
        })
    }

    pub fn config(&self) -> &Config {
        &self.shared.config
    }

    pub fn page(&self, path: &str) -> Option<&Page> {
        self.pages
            .iter()
            .find(|page| page.path.as_deref() == Some(path))
    }

    pub fn not_found(&self) -> Option<&Page> {
        self.pages.iter().find(|page| page.is_not_found())
    }
}

fn discover(root: &Path, config: &Config) -> anyhow::Result<Vec<Page>> {
    let locales = config.locales.len();
    let mut pages = Vec::new();

    for source in files(&root.join("pages"), "html")? {
        let relative = source.strip_prefix(root)?.to_path_buf();
        let name = source.strip_prefix(root.join("pages"))?;
        let name = slashes(name);
        let text = read(&source)?;
        let (front, _) =
            front_matter(&text).with_context(|| format!("in {}", relative.display()))?;
        pages.push(Page {
            path: route(&name, "html"),
            source: relative,
            template: format!("pages/{name}"),
            front: vec![front; locales],
            content: vec![None; locales],
        });
    }

    let default = &config.default_locale().code;
    let content = root.join("content");
    for source in files(&content.join(default), "md")? {
        let name = slashes(source.strip_prefix(content.join(default))?);
        let mut front = Vec::new();
        let mut bodies = Vec::new();
        for locale in &config.locales {
            let relative = Path::new("content").join(&locale.code).join(&name);
            let text = read(&root.join(&relative)).with_context(|| {
                format!(
                    "content/{default}/{name} has no counterpart in {}",
                    locale.code
                )
            })?;
            let (these, markdown) =
                front_matter(&text).with_context(|| format!("in {}", relative.display()))?;
            front.push(these);
            bodies.push(Some(render::body(markdown)));
        }
        let layout = front[0]
            .get("layout")
            .and_then(Json::as_str)
            .with_context(|| format!("content/{default}/{name} names no layout"))?
            .to_owned();
        pages.push(Page {
            path: route(&name, "md"),
            source: Path::new("content").join(default).join(&name),
            template: layout,
            front,
            content: bodies,
        });
    }
    for locale in config.locales.iter().skip(1) {
        for source in files(&content.join(&locale.code), "md")? {
            let name = slashes(source.strip_prefix(content.join(&locale.code))?);
            ensure!(
                content.join(default).join(&name).is_file(),
                "content/{}/{name} has no counterpart in {default}",
                locale.code
            );
        }
    }

    pages.sort_by(|a, b| a.path.cmp(&b.path));
    for pair in pages.windows(2) {
        if pair[0].path == pair[1].path {
            bail!(
                "{} and {} are the same page",
                pair[0].source.display(),
                pair[1].source.display()
            );
        }
    }
    Ok(pages)
}

/// `index.html` → `/`, `blog/index.html` → `/blog/`, `features.html` → `/features`, and
/// `404.html` → the page for paths that are no page.
fn route(name: &str, extension: &str) -> Option<String> {
    let stem = name.strip_suffix(&format!(".{extension}")).unwrap_or(name);
    if stem == "404" {
        return None;
    }
    Some(match stem.strip_suffix("index") {
        Some(folder) => format!("/{folder}"),
        None => format!("/{stem}"),
    })
}

fn slashes(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every file with the extension in the folder and its subfolders, sorted.
pub fn files(folder: &Path, extension: &str) -> anyhow::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return Ok(found);
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if entry.file_type()?.is_dir() {
            found.extend(files(&path, extension)?);
        } else if path.extension().is_some_and(|it| it == extension) {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

pub fn read(path: &Path) -> anyhow::Result<String> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(text.replace("\r\n", "\n"))
}

/// The YAML between the `---` lines a file may start with, and what follows them.
pub fn front_matter(text: &str) -> anyhow::Result<(Map<String, Json>, &str)> {
    let Some(rest) = text.strip_prefix("---\n") else {
        return Ok((Map::new(), text));
    };
    let (yaml, body) = match rest.find("\n---\n") {
        Some(at) => (&rest[..at], &rest[at + 5..]),
        None => match rest.strip_suffix("\n---") {
            Some(yaml) => (yaml, ""),
            None => bail!("its front matter has no closing ---"),
        },
    };
    if yaml.trim().is_empty() {
        return Ok((Map::new(), body));
    }
    match serde_yaml_ng::from_str(yaml).context("its front matter isn't YAML")? {
        Json::Object(map) => Ok((map, body)),
        _ => bail!("its front matter isn't a mapping of keys to values"),
    }
}

/// `data/features.json` as `data.features`, `data/a/b.toml` as `data.a.b`.
fn read_data(folder: &Path) -> anyhow::Result<Json> {
    let mut data = Map::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return Ok(Json::Object(data));
    };
    let mut entries: Vec<_> = entries.collect::<Result<_, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let Some(stem) = path.file_stem().map(|it| it.to_string_lossy().into_owned()) else {
            continue;
        };
        if stem.starts_with('.') {
            continue;
        }
        let value = if entry.file_type()?.is_dir() {
            read_data(&path)?
        } else {
            let text = read(&path)?;
            let parsed: anyhow::Result<Json> = match path.extension().and_then(|it| it.to_str()) {
                Some("json") => serde_json::from_str(&text).map_err(Into::into),
                Some("toml") => toml::from_str(&text).map_err(Into::into),
                Some("yaml" | "yml") => serde_yaml_ng::from_str(&text).map_err(Into::into),
                _ => continue,
            };
            parsed.with_context(|| format!("parsing {}", path.display()))?
        };
        ensure!(
            data.insert(stem.clone(), value).is_none(),
            "data has two files named {stem}"
        );
    }
    Ok(Json::Object(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(route("index.html", "html").as_deref(), Some("/"));
        assert_eq!(route("blog/index.html", "html").as_deref(), Some("/blog/"));
        assert_eq!(route("features.html", "html").as_deref(), Some("/features"));
        assert_eq!(
            route("legal/imprint.md", "md").as_deref(),
            Some("/legal/imprint")
        );
        assert_eq!(route("404.html", "html"), None);
    }

    #[test]
    fn front_matter_is_optional() {
        let (front, body) =
            front_matter("---\ntitle: T\nupdated: 2026-01-02\n---\n\nText\n").unwrap();
        assert_eq!(front["title"], "T");
        assert_eq!(front["updated"], "2026-01-02");
        assert_eq!(body, "\nText\n");
        let (front, body) = front_matter("<p>x</p>").unwrap();
        assert!(front.is_empty());
        assert_eq!(body, "<p>x</p>");
        assert!(front_matter("---\ntitle: T\n").is_err());
        assert!(front_matter("---\n- a\n---\n").is_err());
    }
}

//! Renders pages with minijinja: the environment, the functions templates call, and what a page
//! is rendered with.

use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
    path::Path,
    sync::Arc,
};

use anyhow::Context as _;
use minijinja::{
    AutoEscape, Environment, Error, ErrorKind, State, UndefinedBehavior, Value, context,
    value::{Kwargs, Serde, ValueKind},
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use time::OffsetDateTime;

use crate::{
    highlight, html,
    i18n::Argument,
    project::{self, Page, Project, Shared},
};

pub fn environment(root: &Path, shared: Arc<Shared>) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::SemiStrict);
    env.set_loader(loader(root.to_path_buf()));
    env.set_formatter(|out, state, value| {
        if *state.auto_escape() != AutoEscape::Html || value.is_undefined() || value.is_none() {
            return minijinja::escape_formatter(out, state, value);
        }
        if value.is_safe()
            && let Some(markup) = value.as_str()
        {
            return out.write_str(markup).map_err(Error::from);
        }
        out.write_str(&html::escaped(&value.to_string()))
            .map_err(Error::from)
    });

    let now = OffsetDateTime::now_utc();
    env.add_global(
        "build",
        json(&serde_json::json!({
            "year": now.year(),
            "date": format!("{:04}-{:02}-{:02}", now.year(), u8::from(now.month()), now.day()),
        })),
    );

    let it = shared.clone();
    env.add_function("t", move |state: &State, key: &str, kwargs: Kwargs| {
        let arguments = arguments(&kwargs)?;
        it.i18n
            .format(locale(state, &it)?, key, arguments)
            .map_err(failed)
    });
    let it = shared.clone();
    env.add_function("t_html", move |state: &State, key: &str, kwargs: Kwargs| {
        let arguments = arguments(&kwargs)?;
        it.i18n
            .format_html(locale(state, &it)?, key, arguments)
            .map(Value::from_safe_string)
            .map_err(failed)
    });
    let it = shared.clone();
    env.add_function("url", move |state: &State, path: &str, kwargs: Kwargs| {
        if !path.starts_with('/') {
            return Err(failed(anyhow::anyhow!(
                "url({path:?}) takes a path that starts with /"
            )));
        }
        let code: Option<String> = kwargs.get("locale")?;
        kwargs.assert_all_used()?;
        let index = match code {
            Some(code) => it
                .config
                .locales
                .iter()
                .position(|locale| locale.code == code)
                .ok_or_else(|| failed(anyhow::anyhow!("there is no locale {code}")))?,
            None => locale(state, &it)?,
        };
        Ok(it.config.localized(index, path))
    });
    let it = shared.clone();
    env.add_function("absolute", move |path: &str| {
        format!("{}{path}", it.config.origin)
    });
    let it = shared;
    env.add_function("icon", move |name: &str, class: Option<&str>| {
        let icon = it.icons.get(name).ok_or_else(|| {
            failed(anyhow::anyhow!(
                "there is no icon {name}, neither in icons/ nor in Font Awesome Free"
            ))
        })?;
        Ok::<_, Error>(Value::from_safe_string(icon.render(class.unwrap_or(""))))
    });
    env.add_filter("markdown", |text: &str| {
        Value::from_safe_string(markdown(text))
    });
    env
}

/// Pages from `pages/`, without their front matter, and everything else from `templates/`.
fn loader(
    root: std::path::PathBuf,
) -> impl Fn(&str) -> Result<Option<String>, Error> + Send + Sync + 'static {
    move |name| {
        if name.split('/').any(|part| part == ".." || part.is_empty()) {
            return Ok(None);
        }
        let (path, page) = match name.strip_prefix("pages/") {
            Some(page) => (root.join("pages").join(page), true),
            None => (root.join("templates").join(name), false),
        };
        if !path.is_file() {
            return Ok(None);
        }
        let text = project::read(&path).map_err(failed)?;
        if !page {
            return Ok(Some(text));
        }
        let (_, body) = project::front_matter(&text).map_err(failed)?;
        // blank lines in its place keep the line numbers of errors right
        let lines = text[..text.len() - body.len()].matches('\n').count();
        Ok(Some("\n".repeat(lines) + body))
    }
}

// Serde(value) would do, but a dependency turns on serde_json's arbitrary_precision, which
// serializes numbers as maps.
fn json(value: &serde_json::Value) -> Value {
    use serde_json::Value as Json;
    match value {
        Json::Null => Value::from(()),
        Json::Bool(it) => Value::from(*it),
        Json::Number(it) => it
            .as_i64()
            .map(Value::from)
            .or_else(|| it.as_u64().map(Value::from))
            .unwrap_or_else(|| Value::from(it.as_f64().unwrap_or(f64::NAN))),
        Json::String(it) => Value::from(it.as_str()),
        Json::Array(items) => items.iter().map(json).collect(),
        Json::Object(map) => Value::from(
            map.iter()
                .map(|(key, value)| (Value::from(key.as_str()), json(value)))
                .collect::<indexmap::IndexMap<_, _>>(),
        ),
    }
}

fn failed(error: anyhow::Error) -> Error {
    Error::new(ErrorKind::InvalidOperation, format!("{error:#}"))
}

/// A template's error with everything that led to it.
fn explained(error: &Error) -> anyhow::Error {
    let mut message = format!("{error:#}");
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        let _ = write!(message, "\n{cause:#}");
        source = cause.source();
    }
    anyhow::anyhow!(message)
}

/// The index of the language the page is rendered in.
fn locale(state: &State, shared: &Shared) -> Result<usize, Error> {
    let code = state
        .lookup("locale")
        .and_then(|locale| locale.get_attr("code").ok())
        .and_then(|code| code.as_str().map(str::to_owned))
        .ok_or_else(|| failed(anyhow::anyhow!("there is no locale to render in")))?;
    shared
        .config
        .locales
        .iter()
        .position(|locale| locale.code == code)
        .ok_or_else(|| failed(anyhow::anyhow!("there is no locale {code}")))
}

fn arguments(kwargs: &Kwargs) -> Result<Vec<(String, Argument)>, Error> {
    let mut arguments = Vec::new();
    for name in kwargs.args() {
        let value: Value = kwargs.get(name)?;
        let argument = match value.kind() {
            ValueKind::String => Argument::Text(value.as_str().unwrap_or_default().to_owned()),
            ValueKind::Bool => Argument::Boolean(value.is_true()),
            ValueKind::Number => match i64::try_from(value.clone()) {
                Ok(integer) => Argument::Integer(integer),
                Err(_) => Argument::Number(f64::try_from(value)?),
            },
            kind => {
                return Err(failed(anyhow::anyhow!(
                    "the argument {name} is a {kind}, which a message can't take"
                )));
            }
        };
        arguments.push((name.to_owned(), argument));
    }
    Ok(arguments)
}

/// A Markdown page's body.
#[derive(Debug, Clone)]
pub struct Body {
    /// With a NUL, which Markdown can't contain, where each of the figures goes.
    html: String,
    figures: Vec<Figure>,
    headings: Vec<Heading>,
}

/// What a link to a part of the page needs.
#[derive(Debug, Clone)]
struct Heading {
    level: u8,
    id: String,
    text: String,
}

/// An image that is a template: `![Three steps](figures/steps.html)`, in a paragraph of its own.
#[derive(Debug, Clone)]
struct Figure {
    template: String,
    alt: String,
}

pub fn body(text: &str) -> Body {
    let mut events: Vec<Event> = events(text).collect();
    let mut figures = Vec::new();
    let mut at = 0;
    while at < events.len() {
        if let Some((figure, length)) = figure(&events[at..]) {
            figures.push(figure);
            events.splice(at..at + length, [Event::Html("\0".into())]);
        }
        at += 1;
    }
    let headings = headings(&mut events);
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, events.into_iter());
    Body {
        html,
        figures,
        headings,
    }
}

/// The headings, each with an id of its own: the one the Markdown gives it or one made of its text.
fn headings(events: &mut [Event]) -> Vec<Heading> {
    let mut headings = Vec::new();
    let mut taken = HashSet::new();
    for at in 0..events.len() {
        let (start, rest) = events[at..].split_first_mut().expect("at is in range");
        let Event::Start(Tag::Heading { level, id, .. }) = start else {
            continue;
        };
        let end = rest
            .iter()
            .position(|event| matches!(event, Event::End(TagEnd::Heading(_))))
            .unwrap_or(rest.len());
        let text = plain(&rest[..end]);
        let base = id.as_deref().map_or_else(|| slug(&text), str::to_owned);
        let mut unique = base.clone();
        let mut count = 1;
        while !taken.insert(unique.clone()) {
            count += 1;
            unique = format!("{base}-{count}");
        }
        *id = Some(unique.clone().into());
        headings.push(Heading {
            level: *level as u8,
            id: unique,
            text,
        });
    }
    headings
}

/// `What’s New: Next.js` → `whats-new-next-js`
fn slug(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|char| !matches!(char, '\'' | '’'))
        .flat_map(char::to_lowercase)
        .collect();
    let slug = text
        .split(|char: char| !char.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "section".into()
    } else {
        slug
    }
}

/// The text of the events without its formatting.
fn plain(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Text(text) | Event::Code(text) => Some(text.as_ref()),
            _ => None,
        })
        .collect()
}

/// The figure the events start with, and how many of them it takes up.
fn figure(events: &[Event]) -> Option<(Figure, usize)> {
    let [
        Event::Start(Tag::Paragraph),
        Event::Start(Tag::Image { dest_url, .. }),
        rest @ ..,
    ] = events
    else {
        return None;
    };
    if !dest_url.ends_with(".html") {
        return None;
    }
    let end = rest
        .iter()
        .position(|event| matches!(event, Event::End(TagEnd::Image)))?;
    if !matches!(rest.get(end + 1), Some(Event::End(TagEnd::Paragraph))) {
        return None;
    }
    let alt = plain(&rest[..end]);
    let template = dest_url.to_string();
    Some((Figure { template, alt }, end + 4))
}

pub fn markdown(text: &str) -> String {
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, events(text));
    html
}

fn events(text: &str) -> impl Iterator<Item = Event<'_>> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_HEADING_ATTRIBUTES;
    // a soft break would be a line break, which collapse_whitespace takes away
    let mut events = Parser::new_ext(text, options);
    std::iter::from_fn(move || {
        Some(match events.next()? {
            Event::SoftBreak => Event::Text(" ".into()),
            Event::Start(Tag::CodeBlock(kind)) => {
                let mut code = String::new();
                for event in events.by_ref() {
                    match event {
                        Event::End(TagEnd::CodeBlock) => break,
                        Event::Text(text) => code.push_str(&text),
                        _ => {}
                    }
                }
                Event::Html(code_block(&kind, &code).into())
            }
            event => event,
        })
    })
}

fn code_block(kind: &CodeBlockKind, code: &str) -> String {
    let language = match kind {
        CodeBlockKind::Fenced(info) => info.split([' ', ',']).next().unwrap_or_default(),
        CodeBlockKind::Indented => "",
    };
    if language.is_empty() {
        return format!("<pre><code>{}</code></pre>\n", html::escaped(code));
    }
    let code = highlight::highlight(code, language).unwrap_or_else(|| html::escaped(code));
    let language = html::escaped(language);
    format!("<pre><code class=\"language-{language}\">{code}</code></pre>\n")
}

/// What the page is rendered with besides the project: the `<head>` tags of the frontend bundle,
/// and whether the dev server renders it.
pub struct Frame<'a> {
    pub head: &'a str,
    pub dev: bool,
}

impl Project {
    /// The page in a language, as HTML without the whitespace that only lays out its templates.
    pub fn render(&self, page: &Page, locale: usize, frame: &Frame) -> anyhow::Result<String> {
        let template = self
            .env
            .get_template(&page.template)
            .map_err(|error| anyhow::anyhow!("{error:#}"))
            .with_context(|| format!("{} has no template", page.source.display()))?;
        let content = match &page.content[locale] {
            Some(body) => Some(self.body(body, page, locale, frame)?),
            None => None,
        };
        let html = template
            .render(self.context(page, locale, frame, content))
            .map_err(|error| explained(&error))?;
        Ok(html::collapse_whitespace(&html))
    }

    fn body(
        &self,
        body: &Body,
        page: &Page,
        locale: usize,
        frame: &Frame,
    ) -> anyhow::Result<String> {
        let mut texts = body.html.split('\0');
        let mut html = texts.next().unwrap_or_default().to_owned();
        for (figure, text) in body.figures.iter().zip(texts) {
            let context = context! {
                alt => &figure.alt,
                ..self.context(page, locale, frame, None)
            };
            let markup = self
                .env
                .get_template(&figure.template)
                .and_then(|template| template.render(context))
                .map_err(|error| explained(&error))
                .with_context(|| format!("in the figure {}", figure.template))?;
            html += &markup;
            html += text;
        }
        Ok(html)
    }

    fn context(&self, page: &Page, locale: usize, frame: &Frame, content: Option<String>) -> Value {
        let config = self.config();
        let locales: Vec<Value> = (0..config.locales.len())
            .map(|index| self.locale_value(index))
            .collect();

        let mut fields: BTreeMap<String, Value> = page.front[locale]
            .iter()
            .map(|(key, value)| (key.clone(), json(value)))
            .collect();
        let path = page.path.as_deref();
        fields.insert("path".into(), Value::from(path));
        fields.insert(
            "url".into(),
            Value::from(path.map(|path| config.localized(locale, path))),
        );
        fields.insert(
            "source".into(),
            Value::from(page.source.to_string_lossy().into_owned()),
        );
        if let Some(content) = content {
            fields.insert("content".into(), Value::from_safe_string(content));
        }
        if let Some(body) = &page.content[locale] {
            let headings: Vec<Value> = body
                .headings
                .iter()
                .map(|heading| {
                    context! {
                        level => heading.level,
                        id => &heading.id,
                        text => &heading.text,
                    }
                })
                .collect();
            fields.insert("headings".into(), Value::from(headings));
        }

        let site = BTreeMap::from([
            ("name", Value::from(config.name.clone())),
            ("origin", Value::from(config.origin.clone())),
            ("params", Value::from(Serde(&config.params))),
        ]);
        let funkyt = BTreeMap::from([
            ("head", Value::from_safe_string(frame.head.to_owned())),
            ("dev", Value::from(frame.dev)),
        ]);
        Value::from(BTreeMap::from([
            ("site", Value::from(site)),
            ("locale", locales[locale].clone()),
            ("locales", Value::from(locales)),
            ("page", Value::from(fields)),
            ("data", json(&self.data)),
            ("funkyt", Value::from(funkyt)),
        ]))
    }

    fn locale_value(&self, index: usize) -> Value {
        let locale = &self.config().locales[index];
        let mut fields: BTreeMap<String, Value> = locale
            .extra
            .iter()
            .map(|(key, value)| (key.clone(), Value::from(Serde(value))))
            .collect();
        fields.insert("code".into(), Value::from(locale.code.clone()));
        fields.insert("name".into(), Value::from(locale.name.clone()));
        fields.insert("default".into(), Value::from(index == 0));
        Value::from(fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::project;

    const CONFIG: &str = "name = 'Test'\norigin = 'https://test.dev'\n[[locales]]\ncode = 'en'\nname = 'English'\nog = 'en_US'\n[[locales]]\ncode = 'de'\nname = 'Deutsch'\nog = 'de_DE'\n[tags]\nb = 'strong'\n";

    fn render(files: &[(&str, &str)], path: Option<&str>, locale: usize) -> anyhow::Result<String> {
        let mut all = vec![
            ("funkyt.toml", CONFIG),
            (
                "locales/en.json",
                r#"{"hello": "Hello, <b>{name}</b>", "count": "{n, plural, one {# page} other {# pages}}"}"#,
            ),
            (
                "locales/de.json",
                r#"{"hello": "Hallo, <b>{name}</b>", "count": "{n, plural, one {# Seite} other {# Seiten}}"}"#,
            ),
        ];
        all.extend_from_slice(files);
        let dir = project(&all);
        let project = Project::load(dir.path())?;
        let page = project
            .pages
            .iter()
            .find(|page| page.path.as_deref() == path)
            .context("no such page")?;
        project.render(
            page,
            locale,
            &Frame {
                head: "<meta name=\"x\">",
                dev: false,
            },
        )
    }

    #[test]
    fn a_page_with_a_layout_a_component_and_messages() {
        let html = render(
            &[
                ("templates/layout.html", "<!DOCTYPE html>\n<html lang=\"{{ locale.code }}\">\n  <head>\n    <title>{% block title %}{% endblock %}</title>\n    {{ funkyt.head }}\n  </head>\n  <body>\n    {% block body %}{% endblock %}\n  </body>\n</html>\n"),
                ("templates/components.html", "{% macro card(title, class='') %}\n  <div class=\"card {{ class }}\">\n    <h2>{{ title }}</h2>\n    {{ caller() }}\n  </div>\n{% endmacro %}\n"),
                ("pages/features.html", "---\nview: Features\n---\n{% extends \"layout.html\" %}\n{% from \"components.html\" import card %}\n{% block title %}{{ page.view }} & more{% endblock %}\n{% block body %}\n  {% call card(t_html(\"hello\", name=\"<you>\"), class=\"mt-2\") %}\n    <p>{{ t(\"count\", n=2) }} · {{ url(\"/features\") }} · {{ url(page.path, locale=\"en\") }}</p>\n    {{ icon(\"star\", \"h-3\") | safe }}\n  {% endcall %}\n{% endblock %}\n"),
            ],
            Some("/features"),
            1,
        )
        .unwrap();
        assert!(html.starts_with("<!DOCTYPE html><html lang=\"de\"><head><title>Features & more</title><meta name=\"x\"></head><body><div class=\"card mt-2\"><h2>Hallo, <strong>&lt;you&gt;</strong></h2><p>2 Seiten · /de/features · /en/features</p><svg class=\"h-3\""), "{html}");
    }

    #[test]
    fn markdown_pages_render_in_their_layout() {
        let html = render(
            &[
                ("templates/legal.html", "<h1>{{ page.title }}</h1>\n<div>{{ page.content }}</div>\n"),
                ("content/en/imprint.md", "---\ntitle: Imprint\nlayout: legal.html\n---\n\n## Who\n\nUs & them,\n[here](/x)\n"),
                ("content/de/imprint.md", "---\ntitle: Impressum\nlayout: legal.html\n---\n\n## Wer\n\nWir\n"),
            ],
            Some("/imprint"),
            0,
        )
        .unwrap();
        assert_eq!(
            html,
            "<h1>Imprint</h1><div><h2 id=\"who\">Who</h2><p>Us &amp; them, <a href=\"/x\">here</a></p></div>"
        );
    }

    #[test]
    fn headings_have_ids_and_are_listed() {
        let html = render(
            &[
                (
                    "templates/post.html",
                    "{% for heading in page.headings %}{{ heading.level }} {{ heading.id }} {{ heading.text }}|{% endfor %}{{ page.content }}",
                ),
                (
                    "content/en/post.md",
                    "---\nlayout: post.html\n---\n## What’s *New*: `Next.js` & more\n\n### Setup\n\n### Setup\n\n## Named {#own}\n\n## ?\n",
                ),
                (
                    "content/de/post.md",
                    "---\nlayout: post.html\n---\n## Qualität/Größe\n",
                ),
            ],
            Some("/post"),
            0,
        );
        assert_eq!(
            html.unwrap(),
            "2 whats-new-next-js-more What’s New: Next.js &amp; more|3 setup Setup|3 setup-2 Setup|2 own Named|2 section ?|<h2 id=\"whats-new-next-js-more\">What’s <em>New</em>: <code>Next.js</code> &amp; more</h2><h3 id=\"setup\">Setup</h3><h3 id=\"setup-2\">Setup</h3><h2 id=\"own\">Named</h2><h2 id=\"section\">?</h2>"
        );
        assert_eq!(slug("Qualität/Größe"), "qualität-größe");
    }

    #[test]
    fn an_image_that_is_a_template_is_rendered_in_its_place() {
        let files = [
            ("templates/post.html", "<main>{{ page.content }}</main>"),
            (
                "templates/figures/steps.html",
                "<figure role=\"img\" aria-label=\"{{ alt }}\">{{ t(\"count\", n=2) }} {{ page.path }}</figure>",
            ),
            (
                "content/en/post.md",
                "---\nlayout: post.html\n---\nOne[^1]\n\n![Steps & \"more\"](figures/steps.html)\n\nTwo[^2] ![x](/x.webp)\n\n[^1]: a\n\n[^2]: b\n",
            ),
            (
                "content/de/post.md",
                "---\nlayout: post.html\n---\n![Schritte](figures/steps.html)\n",
            ),
        ];
        assert_eq!(
            render(&files, Some("/post"), 1).unwrap(),
            "<main><figure role=\"img\" aria-label=\"Schritte\">2 Seiten /post</figure></main>"
        );
        let html = render(&files, Some("/post"), 0).unwrap();
        assert!(html.contains("</p><figure role=\"img\" aria-label=\"Steps &amp; &quot;more&quot;\">2 pages /post</figure><p>Two"), "{html}");
        assert!(html.contains("<a href=\"#2\">2</a>"), "{html}");
        assert!(html.contains("<img src=\"/x.webp\" alt=\"x\""), "{html}");

        let missing = [files[0], files[2], files[3]];
        let error = render(&missing, Some("/post"), 1).unwrap_err();
        assert!(
            format!("{error:#}").contains("in the figure figures/steps.html"),
            "{error:#}"
        );
    }

    #[test]
    fn numbers_stay_numbers_and_maps_keep_their_order() {
        let html = render(
            &[
                ("data/shop.json", r#"{"items": 3, "price": 1.5, "nested": {"b": 1, "a": 2}}"#),
                ("pages/index.html", "---\norder: 7\n---\n{{ data.shop.items + 1 }} {{ data.shop.price }} {{ page.order }} {{ data.shop.nested | list | join(',') }} {{ build.year // 1000 }}"),
            ],
            Some("/"),
            0,
        )
        .unwrap();
        assert_eq!(html, "4 1.5 7 b,a 2");
    }

    #[test]
    fn mistakes_fail_and_say_where() {
        let error = render(
            &[("pages/index.html", "\n<p>{{ t(\"hello\") }}</p>\n")],
            Some("/"),
            0,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("the message hello takes name; this call gives none"),
            "{error}"
        );
        assert!(error.contains("pages/index.html"), "{error}");
        let error = render(&[("pages/index.html", "{{ missing.thing }}")], Some("/"), 0)
            .unwrap_err()
            .to_string();
        assert!(error.contains("undefined"), "{error}");
        let error = render(
            &[("pages/index.html", "{{ icon(\"nope\") }}")],
            Some("/"),
            0,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("there is no icon nope"), "{error}");
    }
}

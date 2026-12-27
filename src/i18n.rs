//! The messages of every language, from `locales/<code>.json`, in ICU MessageFormat. Loading them
//! checks that every language has the messages of the default one, with the same arguments and
//! tags; formatting one checks its call against the default language's message.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::Path,
};

use anyhow::{Context, bail};
use formatjs_icu_messageformat::{IcuMessageFormat, Part, Value, Values};
use formatjs_icu_messageformat_parser::{ArgumentKind, message_arguments};

use crate::{config::Config, html};

/// What a message takes: the names of its arguments and of its tags.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Signature {
    arguments: BTreeSet<String>,
    tags: BTreeSet<String>,
}

pub struct I18n {
    codes: Vec<String>,
    /// Per language, in the order of the config.
    messages: Vec<HashMap<String, IcuMessageFormat>>,
    signatures: HashMap<String, Signature>,
    /// The opening tag of each tag `t_html` fills in, with its element's name.
    tags: BTreeMap<String, (String, String)>,
}

/// An argument of a message.
pub enum Argument {
    Text(String),
    Integer(i64),
    Number(f64),
    Boolean(bool),
}

impl I18n {
    pub fn load(root: &Path, config: &Config) -> anyhow::Result<Self> {
        let codes: Vec<String> = config.locales.iter().map(|it| it.code.clone()).collect();
        let mut messages = Vec::new();
        let mut signatures: Vec<HashMap<String, Signature>> = Vec::new();
        let mut problems = Vec::new();
        for code in &codes {
            let path = Path::new("locales").join(format!("{code}.json"));
            let text = fs::read_to_string(root.join(&path))
                .with_context(|| format!("reading {}", path.display()))?;
            let json: serde_json::Value = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", path.display()))?;
            let mut flat = BTreeMap::new();
            flatten(&json, String::new(), &mut flat)
                .with_context(|| format!("in {}", path.display()))?;

            let mut compiled = HashMap::new();
            let mut these = HashMap::new();
            for (key, source) in flat {
                match IcuMessageFormat::try_new(&source) {
                    Ok(message) => {
                        these.insert(key.clone(), signature(&message));
                        compiled.insert(key, message);
                    }
                    Err(error) => {
                        problems.push(format!("{}: the message {key}: {error}", path.display()));
                    }
                }
            }
            messages.push(compiled);
            signatures.push(these);
        }

        let (default, others) = signatures.split_first().context("no locales")?;
        for (code, these) in codes.iter().skip(1).zip(others) {
            let file = format!("locales/{code}.json");
            let mut keys: Vec<_> = default.keys().chain(these.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                match (default.get(key), these.get(key)) {
                    (Some(_), None) => problems.push(format!("{file} has no message {key}")),
                    (None, Some(_)) => problems.push(format!(
                        "{file} has the message {key}, which locales/{}.json lacks",
                        codes[0]
                    )),
                    (Some(want), Some(have)) if want != have => problems.push(format!(
                        "{file}: the message {key} takes {}, but in locales/{}.json {}",
                        describe(have),
                        codes[0],
                        describe(want)
                    )),
                    _ => {}
                }
            }
        }
        if !problems.is_empty() {
            bail!("the messages don't fit:\n  {}", problems.join("\n  "));
        }

        let tags = config
            .tags
            .iter()
            .map(|(name, open)| {
                let element = open
                    .split_whitespace()
                    .next()
                    .with_context(|| format!("funkyt.toml: the tag {name} is empty"))?;
                Ok((name.clone(), (open.clone(), element.to_owned())))
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            signatures: default.clone(),
            codes,
            messages,
            tags,
        })
    }

    /// The message as text. Fails unless `key` is a message of the default language that takes
    /// exactly `arguments` and has no tags.
    pub fn format(
        &self,
        locale: usize,
        key: &str,
        arguments: Vec<(String, Argument)>,
    ) -> anyhow::Result<String> {
        let signature = self.check(key, &arguments)?;
        if let Some(tag) = signature.tags.first() {
            bail!("the message {key} has a <{tag}> tag: format it with t_html");
        }
        let values: Values<String> = arguments
            .into_iter()
            .map(|(name, argument)| (name, argument.into_value()))
            .collect();
        self.message(locale, key)
            .format_to_string(&self.codes[locale], &values)
            .with_context(|| format!("formatting the message {key} in {}", self.codes[locale]))
    }

    /// The message as HTML: its text and arguments escaped, its tags the configured markup.
    pub fn format_html(
        &self,
        locale: usize,
        key: &str,
        arguments: Vec<(String, Argument)>,
    ) -> anyhow::Result<String> {
        let signature = self.check(key, &arguments)?;
        let mut values: Values<String> = arguments
            .into_iter()
            .map(|(name, argument)| (name, argument.into_value()))
            .collect();
        for tag in &signature.tags {
            let Some((open, element)) = self.tags.get(tag).cloned() else {
                bail!("the message {key} has a <{tag}> tag, which funkyt.toml's [tags] lacks");
            };
            values.insert(
                tag.clone(),
                Value::tag(move |parts| {
                    Ok(vec![Part::Object(format!(
                        "<{open}>{}</{element}>",
                        markup(parts)
                    ))])
                }),
            );
        }
        let parts = self
            .message(locale, key)
            .format_to_parts(&self.codes[locale], &values)
            .with_context(|| format!("formatting the message {key} in {}", self.codes[locale]))?;
        Ok(markup(parts))
    }

    fn check(&self, key: &str, arguments: &[(String, Argument)]) -> anyhow::Result<&Signature> {
        let signature = self
            .signatures
            .get(key)
            .with_context(|| format!("locales/{}.json has no message {key}", self.codes[0]))?;
        let given: BTreeSet<String> = arguments.iter().map(|(name, _)| name.clone()).collect();
        if given != signature.arguments {
            bail!(
                "the message {key} takes {}; this call gives {}",
                names(&signature.arguments, "no arguments"),
                names(&given, "none")
            );
        }
        Ok(signature)
    }

    fn message(&self, locale: usize, key: &str) -> &IcuMessageFormat {
        &self.messages[locale][key]
    }
}

impl Argument {
    fn into_value(self) -> Value<String> {
        match self {
            Self::Text(text) => Value::String(text),
            Self::Integer(number) => Value::Integer(number),
            Self::Number(number) => Value::Number(number),
            Self::Boolean(yes) => Value::Boolean(yes),
        }
    }
}

/// Nested objects become keys joined with dots.
fn flatten(
    json: &serde_json::Value,
    prefix: String,
    out: &mut BTreeMap<String, String>,
) -> anyhow::Result<()> {
    match json {
        serde_json::Value::String(message) => {
            out.insert(prefix, message.clone());
        }
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                let key = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten(value, key, out)?;
            }
        }
        _ => bail!("{prefix} is neither a message nor an object of messages"),
    }
    Ok(())
}

/// The names of a message's arguments, in every branch of a plural or select, and of its tags.
fn signature(message: &IcuMessageFormat) -> Signature {
    let mut signature = Signature::default();
    for (name, kinds) in message_arguments(message.get_ast()) {
        if kinds.contains(&ArgumentKind::Tag) {
            signature.tags.insert(name.clone());
        }
        if kinds.iter().any(|kind| *kind != ArgumentKind::Tag) {
            signature.arguments.insert(name);
        }
    }
    signature
}

fn describe(signature: &Signature) -> String {
    let tags: BTreeSet<String> = signature
        .tags
        .iter()
        .map(|tag| format!("<{tag}>"))
        .collect();
    format!(
        "{} and {}",
        names(&signature.arguments, "no arguments"),
        names(&tags, "no tags")
    )
}

fn names(names: &BTreeSet<String>, none: &str) -> String {
    if names.is_empty() {
        none.to_owned()
    } else {
        names.iter().cloned().collect::<Vec<_>>().join(", ")
    }
}

/// Parts as HTML: text escaped, markup as it is.
fn markup(parts: Vec<Part<String>>) -> String {
    let mut out = String::new();
    for part in parts {
        match part {
            Part::Literal(text) => html::escape(&text, &mut out),
            Part::Object(markup) => out.push_str(&markup),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::project;

    fn i18n(en: &str, de: &str) -> anyhow::Result<I18n> {
        let root = project(&[("locales/en.json", en), ("locales/de.json", de)]);
        let config: Config = toml::from_str(
            "name = 'T'\norigin = 'https://t.test'\n[[locales]]\ncode = 'en'\nname = 'English'\n[[locales]]\ncode = 'de'\nname = 'Deutsch'\n[tags]\nb = 'strong'\nhi = 'span class=\"hi\"'\n",
        )?;
        I18n::load(root.path(), &config)
    }

    #[test]
    fn formats_text_and_html() {
        let i18n = i18n(
            r#"{"a": "{count, plural, one {# thing} other {# things}} & more", "b": {"c": "It's <b>{name}</b> & <hi>you</hi>"}}"#,
            r#"{"a": "{count, plural, one {# Ding} other {# Dinge}}", "b": {"c": "<b>{name}</b> <hi>du</hi>"}}"#,
        )
        .unwrap();
        let count = || vec![("count".to_owned(), Argument::Integer(3))];
        assert_eq!(i18n.format(0, "a", count()).unwrap(), "3 things & more");
        assert_eq!(i18n.format(1, "a", count()).unwrap(), "3 Dinge");
        let name = || vec![("name".to_owned(), Argument::Text("<x>".to_owned()))];
        assert_eq!(
            i18n.format_html(0, "b.c", name()).unwrap(),
            r#"It's <strong>&lt;x&gt;</strong> &amp; <span class="hi">you</span>"#
        );
        assert!(
            i18n.format(0, "b.c", name())
                .unwrap_err()
                .to_string()
                .contains("t_html")
        );
    }

    #[test]
    fn calls_have_to_fit_their_message() {
        let i18n = i18n(r#"{"a": "{x} and {y}"}"#, r#"{"a": "{y} und {x}"}"#).unwrap();
        let error = i18n
            .format(0, "a", vec![("x".to_owned(), Argument::Integer(1))])
            .unwrap_err()
            .to_string();
        assert_eq!(error, "the message a takes x, y; this call gives x");
        let error = i18n.format(0, "b", vec![]).unwrap_err().to_string();
        assert_eq!(error, "locales/en.json has no message b");
    }

    #[test]
    fn every_language_has_the_same_messages() {
        let error = i18n(r#"{"a": "A {x}", "b": "B"}"#, r#"{"a": "A", "c": "C"}"#)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("locales/de.json: the message a takes no arguments and no tags, but in locales/en.json x and no tags"), "{error}");
        assert!(
            error.contains("locales/de.json has no message b"),
            "{error}"
        );
        assert!(
            error.contains("locales/de.json has the message c, which locales/en.json lacks"),
            "{error}"
        );
    }

    #[test]
    fn unknown_tags_fail() {
        let i18n = i18n(r#"{"a": "<u>x</u>"}"#, r#"{"a": "<u>y</u>"}"#).unwrap();
        let error = i18n.format_html(0, "a", vec![]).unwrap_err().to_string();
        assert!(error.contains("[tags] lacks"), "{error}");
    }
}

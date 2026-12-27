//! `funkyt.toml`, which marks a project's root.

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail, ensure};
use serde::Deserialize;

pub const FILE: &str = "funkyt.toml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The funkyt versions the project works with, as a Cargo version requirement like "0.1".
    pub funkyt: Option<String>,
    pub name: String,
    /// Where the site is served, for the URLs that have to be absolute.
    pub origin: String,
    pub host: Option<Host>,
    /// The first is the default.
    pub locales: Vec<LocaleConfig>,
    /// The tags `t_html` fills in: a tag's name, and the opening tag it becomes.
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
    pub llms: Option<Llms>,
    #[serde(default)]
    pub tailwind: Tailwind,
    #[serde(default)]
    pub dev: Dev,
    #[serde(default)]
    pub shoot: Vec<Shot>,
    /// Anything else the templates should know, as `site.params`.
    #[serde(default)]
    pub params: toml::Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    Netlify,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocaleConfig {
    pub code: String,
    /// Its name in itself.
    pub name: String,
    /// Anything else the templates should know about the language, like `locale.og`.
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Llms {
    /// A line after the summary, like where the other languages are.
    pub note: Option<String>,
    /// Taken off the end of every page's title.
    pub title_suffix: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tailwind {
    #[serde(default = "default_tailwind")]
    pub version: String,
}

impl Default for Tailwind {
    fn default() -> Self {
        Self {
            version: default_tailwind(),
        }
    }
}

fn default_tailwind() -> String {
    crate::assets::tailwind::VERSION.to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dev {
    #[serde(default = "default_port")]
    pub port: u16,
}

impl Default for Dev {
    fn default() -> Self {
        Self {
            port: default_port(),
        }
    }
}

const fn default_port() -> u16 {
    8080
}

/// A picture `funkyt shoot` takes of a page of the dev server. `{locale}` in `page` and `file`
/// makes one per language, and `{posts.slug}` one per entry of `data.posts`, with its `slug`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    pub page: String,
    /// Where it goes, under `static/`: a `.png`, a `.jpg`, or an `.ico`, which holds one picture
    /// per side of `sizes`.
    pub file: String,
    pub size: Option<[u32; 2]>,
    pub sizes: Option<Vec<u32>>,
    /// How many times smaller than the picture the page is laid out.
    #[serde(default = "one")]
    pub scale: f64,
}

const fn one() -> f64 {
    1.0
}

impl Config {
    pub fn read(root: &Path) -> anyhow::Result<Self> {
        let path = root.join(FILE);
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let config: Self = toml::from_str(&text).with_context(|| format!("in {FILE}"))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> anyhow::Result<()> {
        if let Some(wanted) = &self.funkyt {
            let requirement = semver::VersionReq::parse(wanted)
                .with_context(|| format!("{FILE}: funkyt = {wanted:?} isn't a version"))?;
            let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
            ensure!(
                requirement.matches(&version),
                "this project wants funkyt {wanted}, but this is funkyt {version}"
            );
        }
        ensure!(!self.locales.is_empty(), "{FILE} names no locales");
        ensure!(
            !self.origin.ends_with('/'),
            "{FILE}: origin ends in a /, which every path starts with"
        );
        for shot in &self.shoot {
            ensure!(
                [".png", ".jpg", ".ico"]
                    .iter()
                    .any(|it| shot.file.ends_with(it)),
                "{FILE}: the shot {} is none of .png, .jpg and .ico",
                shot.file
            );
            match (shot.file.ends_with(".ico"), &shot.size, &shot.sizes) {
                (true, None, Some(sizes)) if !sizes.is_empty() => {}
                (false, Some(_), None) => {}
                (true, ..) => bail!("{FILE}: the shot {} needs sizes", shot.file),
                (false, ..) => bail!("{FILE}: the shot {} needs a size", shot.file),
            }
        }
        Ok(())
    }

    pub fn default_locale(&self) -> &LocaleConfig {
        &self.locales[0]
    }

    /// A site path in a language: `/features` → `/de/features`. A site in one language has
    /// no prefix.
    /// `/de/features` → German and `/features`, `/de/` → German and `/`, `/de` → German and
    /// nothing.
    pub fn split_locale<'a>(&self, path: &'a str) -> Option<(usize, &'a str)> {
        let rest = path.strip_prefix('/')?;
        let (code, rest) = match rest.find('/') {
            Some(at) => rest.split_at(at),
            None => (rest, ""),
        };
        let locale = self.locales.iter().position(|it| it.code == code)?;
        Some((locale, rest))
    }

    pub fn localized(&self, locale: usize, path: &str) -> String {
        if self.locales.len() == 1 {
            path.to_owned()
        } else {
            format!("/{}{path}", self.locales[locale].code)
        }
    }
}

/// The folder of the `funkyt.toml` in the working directory or above it.
pub fn find_root() -> anyhow::Result<PathBuf> {
    let start = env::current_dir()?;
    start
        .ancestors()
        .find(|folder| folder.join(FILE).is_file())
        .map(Path::to_path_buf)
        .with_context(|| {
            format!(
                "no {FILE} in {} or above it; `funkyt new` makes a project",
                start.display()
            )
        })
}

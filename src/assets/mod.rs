//! The frontend bundle: the scripts, the stylesheet and the files it points to, which one Rolldown
//! run makes in memory, and the `<head>` tags that load them.

mod bundle;
mod runtime;
mod styles;
pub mod tailwind;

use std::{collections::BTreeMap, fmt::Write as _};

use crate::config::{Config, Host};

/// Where the bundle is served.
pub const BASE: &str = "/assets/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Minified, and with a hash of the content in every name, so browsers can keep it forever.
    Build,
    /// With source maps, and the same names from change to change.
    Dev,
}

#[derive(Debug)]
pub struct Assets {
    entry: String,
    /// The chunks the entry imports, to preload.
    imports: Vec<String>,
    style: String,
    /// The runtime compares it across navigations to notice a new deploy.
    version: String,
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Assets {
    /// What a page's tags name without a bundle behind them, for `funkyt check`.
    pub fn placeholder() -> Self {
        Self {
            entry: "main.js".to_owned(),
            imports: Vec::new(),
            style: "app.css".to_owned(),
            version: "check".to_owned(),
            files: BTreeMap::new(),
        }
    }

    /// The tags for a page's `<head>`. A live page listens for the dev server's events.
    pub fn head(&self, config: &Config, live: bool) -> String {
        let mut head = format!(r#"<meta name="asset-version" content="{}">"#, self.version);
        if config.host == Some(Host::Netlify) && config.locales.len() > 1 {
            head.push_str(r#"<meta name="funkyt-lang-cookie" content="nf_lang">"#);
        }
        if live {
            head.push_str(r#"<meta name="funkyt-events" content="/_funkyt/events">"#);
        }
        let _ = write!(
            head,
            r#"<link rel="stylesheet" href="{BASE}{}"><script type="module" src="{BASE}{}"></script>"#,
            self.style, self.entry
        );
        for import in &self.imports {
            let _ = write!(head, r#"<link rel="modulepreload" href="{BASE}{import}">"#);
        }
        head
    }

    pub fn same_style(&self, other: &Self) -> bool {
        self.files.get(&self.style) == other.files.get(&other.style)
    }

    pub fn same_scripts(&self, other: &Self) -> bool {
        self.scripts().eq(other.scripts())
    }

    fn scripts(&self) -> impl Iterator<Item = (&String, &Vec<u8>)> {
        self.files.iter().filter(|(name, _)| name.ends_with(".js"))
    }
}

/// A hash that stays the same from build to build for the same bytes.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

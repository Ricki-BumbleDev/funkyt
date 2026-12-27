//! The stylesheet as a module of the bundle: the runtime imports `funkyt:styles`, which this
//! plugin makes of `styles/app.css` with Tailwind. Tailwind leaves each `url()` as its file wrote
//! it, so the plugin finds that file through the source map, adds what the URL points to to the
//! bundle and points the URL there. A build minifies the result.

use std::{
    borrow::Cow,
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use base64::Engine;
use rolldown::plugin::{
    HookLoadArgs, HookLoadOutput, HookLoadReturn, HookResolveIdArgs, HookResolveIdOutput,
    HookResolveIdReturn, HookUsage, Plugin, PluginContext, SharedLoadPluginContext,
};
use rolldown_common::{EmittedAsset, ModuleType};
use rolldown_error::{BuildDiagnostic, CausedPlugin};

use super::{BASE, Mode, runtime, tailwind};

const INPUT: &str = "styles/app.css";
const MODULE: &str = "funkyt:styles";

#[derive(Debug)]
pub struct Styles {
    root: PathBuf,
    tailwind: tailwind::Cli,
    mode: Mode,
}

impl Styles {
    /// The stylesheet's name before it gets a hash.
    pub const FILE: &str = "app.css";

    pub fn new(root: &Path, tailwind: tailwind::Cli, mode: Mode) -> Self {
        Self {
            root: root.to_path_buf(),
            tailwind,
            mode,
        }
    }

    /// Adds the stylesheet and the files it points to to the bundle.
    async fn emit(&self, ctx: &SharedLoadPluginContext) -> anyhow::Result<()> {
        ensure!(self.root.join(INPUT).is_file(), "{INPUT} is missing");
        let raw = self.tailwind.compile(&self.root, INPUT).await?;
        let (css, map) = split(&raw)?;

        let mut out = String::with_capacity(css.len());
        let mut done = 0;
        for Reference { value, file } in references(css, map.as_ref(), &self.root)? {
            let source = fs::read(&file).with_context(|| {
                format!(
                    "the stylesheet's url({}) points to {}, which can't be read",
                    &css[value.clone()],
                    file.display()
                )
            })?;
            let name = file.file_name().map(|it| it.to_string_lossy().into_owned());
            let id = ctx.emit_file_async(asset(name, source.into())).await?;
            out.push_str(&css[done..value.start]);
            out.push_str(&format!("\"{BASE}{}\"", ctx.get_file_name(&id)?));
            done = value.end;
        }
        out.push_str(&css[done..]);
        if self.mode == Mode::Build {
            out = self.tailwind.minify(&self.root, &out).await?;
            out.truncate(out.trim_end().len());
        }
        out.push('\n');
        out.push_str(&minify(runtime::CSS));

        ctx.emit_file_async(EmittedAsset {
            // funkyt dev swaps the stylesheet by its name
            file_name: (self.mode == Mode::Dev).then(|| Self::FILE.into()),
            ..asset(Some(Self::FILE.to_owned()), out.into())
        })
        .await?;
        Ok(())
    }
}

impl Plugin for Styles {
    fn name(&self) -> Cow<'static, str> {
        MODULE.into()
    }

    fn register_hook_usage(&self) -> HookUsage {
        HookUsage::ResolveId | HookUsage::Load
    }

    async fn resolve_id(
        &self,
        _ctx: &PluginContext,
        args: &HookResolveIdArgs<'_>,
    ) -> HookResolveIdReturn {
        Ok((args.specifier == MODULE).then(|| HookResolveIdOutput {
            id: MODULE.into(),
            ..HookResolveIdOutput::default()
        }))
    }

    async fn load(&self, ctx: SharedLoadPluginContext, args: &HookLoadArgs<'_>) -> HookLoadReturn {
        if args.id != MODULE {
            return Ok(None);
        }
        // Rolldown shows the cause of a plugin's error only if it comes as a diagnostic
        self.emit(&ctx).await.map_err(|error| {
            BuildDiagnostic::plugin_error(CausedPlugin::new(self.name()), error)
        })?;
        Ok(Some(HookLoadOutput {
            module_type: Some(ModuleType::Js),
            ..HookLoadOutput::default()
        }))
    }
}

fn asset(name: Option<String>, source: rolldown_common::StrOrBytes) -> EmittedAsset {
    EmittedAsset {
        name,
        original_file_name: None,
        file_name: None,
        immutable: false,
        source,
    }
}

/// Tailwind's output without the source map at its end, and that map.
fn split(raw: &str) -> anyhow::Result<(&str, Option<SourceMap>)> {
    const COMMENT: &str = "/*# sourceMappingURL=data:application/json;base64,";
    let Some(at) = raw.rfind(COMMENT) else {
        return Ok((raw.trim_end(), None));
    };
    let data = raw[at + COMMENT.len()..].trim_end().trim_end_matches("*/");
    let json = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .context("Tailwind's source map isn't base64")?;
    let map = serde_json::from_slice(&json).context("Tailwind's source map isn't JSON")?;
    Ok((raw[..at].trim_end(), Some(map)))
}

/// A relative `url()`: where its value is in the stylesheet, and the file it points to.
#[derive(Debug, PartialEq, Eq)]
struct Reference {
    value: Range<usize>,
    file: PathBuf,
}

fn references(css: &str, map: Option<&SourceMap>, root: &Path) -> anyhow::Result<Vec<Reference>> {
    let lines = map.map(|map| decode(&map.mappings)).unwrap_or_default();
    let mut references = Vec::new();
    let mut from = 0;
    while let Some(at) = css[from..].find("url(").map(|at| from + at) {
        let start = at + "url(".len();
        let end = start + css[start..].find(')').context("a url( isn't closed")?;
        let url = css[start..end].trim().trim_matches(['"', '\'']);
        if is_relative(url) {
            let (line, column) = position(css, at);
            let source = lines
                .get(line)
                .and_then(|segments| segments.iter().rev().find(|it| it.0 <= column))
                .and_then(|segment| map?.sources.get(segment.1));
            let folder = source
                .and_then(|source| Path::new("/").join(source).parent().map(Path::to_path_buf))
                .unwrap_or_else(|| root.join("styles"));
            let path = url.split(['?', '#']).next().unwrap_or(url);
            references.push(Reference {
                value: start..end,
                file: folder.join(path),
            });
        }
        from = end;
    }
    Ok(references)
}

#[derive(serde::Deserialize)]
struct SourceMap {
    sources: Vec<String>,
    mappings: String,
}

fn is_relative(url: &str) -> bool {
    !(url.is_empty() || url.starts_with('/') || url.starts_with('#') || url.contains(':'))
}

/// The line and the UTF-16 column of a byte offset, as source maps count them.
fn position(text: &str, offset: usize) -> (usize, u32) {
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    let column = before[start..].encode_utf16().count();
    (line, u32::try_from(column).unwrap_or(u32::MAX))
}

/// Per generated line, its segments' columns and the index of their source.
fn decode(mappings: &str) -> Vec<Vec<(u32, usize)>> {
    let mut lines = Vec::new();
    let mut source: i64 = 0;
    for line in mappings.split(';') {
        let mut column: i64 = 0;
        let mut segments = Vec::new();
        for segment in line.split(',').filter(|it| !it.is_empty()) {
            let fields = vlq(segment);
            if let Some(delta) = fields.first() {
                column += delta;
            }
            if let Some(delta) = fields.get(1) {
                source += delta;
                if let (Ok(column), Ok(source)) = (u32::try_from(column), usize::try_from(source)) {
                    segments.push((column, source));
                }
            }
        }
        lines.push(segments);
    }
    lines
}

fn vlq(segment: &str) -> Vec<i64> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut values = Vec::new();
    let (mut value, mut shift) = (0i64, 0);
    for byte in segment.bytes() {
        let Some(digit) = ALPHABET.iter().position(|it| *it == byte) else {
            break;
        };
        let digit = digit as i64;
        value += (digit & 31) << shift;
        if digit & 32 == 0 {
            let negative = value & 1 == 1;
            value >>= 1;
            values.push(if negative { -value } else { value });
            value = 0;
            shift = 0;
        } else {
            shift += 5;
        }
    }
    values
}

/// Comments out, and whitespace down to what separates tokens.
fn minify(css: &str) -> String {
    let mut text = String::new();
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        text.push_str(&rest[..at]);
        rest = rest[at..]
            .find("*/")
            .map_or("", |end| &rest[at + end + 2..]);
    }
    text.push_str(rest);
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = words.join(" ");
    for token in ["{", "}", ";", ":", ","] {
        out = out
            .replace(&format!(" {token}"), token)
            .replace(&format!("{token} "), token);
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vlq_and_mappings() {
        assert_eq!(vlq("AAAA"), vec![0, 0, 0, 0]);
        assert_eq!(vlq("gBACD"), vec![16, 0, 1, -1]);
        assert_eq!(
            decode("AAAA,ICAA;KAAA"),
            vec![vec![(0, 0), (4, 1)], vec![(5, 1)]]
        );
    }

    #[test]
    fn urls_belong_to_the_files_that_wrote_them() {
        let css = ".a{src:url(./fonts/a.woff2)}.b{background:url(\"./x.png?v=1\")}.c{background:url(data:image/png;base64,AA)}";
        // the first rule comes from styles/app.css, the second from vendor/x.css
        let map = serde_json::json!({
            "version": 3,
            "sources": ["site/styles/app.css", "site/vendor/x.css"],
            "mappings": "AAAA,4BCAA,iCDAA",
        });
        let raw = format!(
            "{css}\n/*# sourceMappingURL=data:application/json;base64,{} */\n",
            base64::engine::general_purpose::STANDARD.encode(map.to_string())
        );
        let (split, map) = split(&raw).unwrap();
        assert_eq!(split, css);
        let found: Vec<_> = references(css, map.as_ref(), Path::new("/elsewhere"))
            .unwrap()
            .into_iter()
            .map(|it| (&css[it.value], it.file))
            .collect();
        assert_eq!(
            found,
            [
                ("./fonts/a.woff2", "/site/styles/./fonts/a.woff2".into()),
                ("\"./x.png?v=1\"", "/site/vendor/./x.png".into()),
            ]
        );
    }

    #[test]
    fn runtime_css_minifies() {
        assert_eq!(
            minify("/* a */\n.a {\n  b: c;\n}\n.d::e { f: g }\n"),
            ".a{b:c;}.d::e{f:g}\n"
        );
    }
}

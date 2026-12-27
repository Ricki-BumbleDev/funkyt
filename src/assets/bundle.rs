//! Bundles the runtime, the project's elements and its stylesheet with Rolldown: one entry, the
//! runtime, and a chunk per element, which the runtime imports once its tag appears on a page.

use std::{collections::BTreeMap, path::Path};

use anyhow::Context;
use rolldown::{
    Bundler, BundlerOptions, InputItem, OutputFormat, Platform, RawMinifyOptions, ResolveOptions,
    SourceMapType, plugin::Plugin,
};
use rolldown_common::Output;
use rolldown_error::BuildDiagnostic;

use super::{Assets, Mode, fnv1a, runtime, styles::Styles, tailwind};
use crate::config::Config;

impl Assets {
    pub async fn bundle(root: &Path, config: &Config, mode: Mode) -> anyhow::Result<Self> {
        bundle(root, tailwind::Cli::get(&config.tailwind.version)?, mode).await
    }
}

async fn bundle(root: &Path, tailwind: tailwind::Cli, mode: Mode) -> anyhow::Result<Assets> {
    runtime::write(root)?;
    let runtime = root.join(runtime::FOLDER);
    let names = match mode {
        Mode::Build => "[name]-[hash].js",
        Mode::Dev => "[name].js",
    };
    let options = BundlerOptions {
        input: Some(vec![InputItem {
            name: Some("main".to_owned()),
            import: runtime.join("main.ts").to_string_lossy().into_owned(),
        }]),
        cwd: Some(root.to_path_buf()),
        entry_filenames: Some(names.to_owned().into()),
        chunk_filenames: Some(names.to_owned().into()),
        asset_filenames: Some("[name]-[hash][extname]".to_owned().into()),
        format: Some(OutputFormat::Esm),
        platform: Some(Platform::Browser),
        minify: Some(RawMinifyOptions::Bool(mode == Mode::Build)),
        sourcemap: (mode == Mode::Dev).then_some(SourceMapType::File),
        resolve: Some(ResolveOptions {
            alias: Some(vec![(
                "funkyt".to_owned(),
                vec![Some(
                    runtime.join("index.ts").to_string_lossy().into_owned(),
                )],
            )]),
            ..ResolveOptions::default()
        }),
        ..BundlerOptions::default()
    };
    let styles = Styles::new(root, tailwind, mode);
    let mut bundler = Bundler::with_plugins(options, vec![Plugin::new_shared(styles)])
        .map_err(|error| anyhow::anyhow!(explain(&error)))?;
    let output = bundler
        .generate()
        .await
        .map_err(|error| anyhow::anyhow!("bundling the assets failed:\n{}", explain(&error)))?;
    bundler
        .close()
        .await
        .map_err(|error| anyhow::anyhow!(explain(&error)))?;
    if !output.warnings.is_empty() {
        eprintln!("{}", explain(&output.warnings));
    }

    let (entry, imports) = output
        .assets
        .iter()
        .find_map(|output| match output {
            Output::Chunk(chunk) if chunk.is_entry && chunk.name == "main" => Some((
                chunk.filename.to_string(),
                chunk.imports.iter().map(ToString::to_string).collect(),
            )),
            _ => None,
        })
        .context("Rolldown made no entry")?;
    let style = output
        .assets
        .iter()
        .find_map(|output| match output {
            Output::Asset(asset) if asset.names.iter().any(|it| it == Styles::FILE) => {
                Some(asset.filename.to_string())
            }
            _ => None,
        })
        .context("Rolldown made no stylesheet")?;
    let version = match mode {
        Mode::Build => format!("{:016x}", fnv1a(format!("{style} {entry}").as_bytes())),
        Mode::Dev => "dev".to_owned(),
    };
    let files: BTreeMap<_, _> = output
        .assets
        .iter()
        .map(|output| {
            (
                output.filename().to_owned(),
                output.content_as_bytes().to_vec(),
            )
        })
        .collect();
    Ok(Assets {
        entry,
        imports,
        style,
        version,
        files,
    })
}

/// Rolldown's messages, with the lines of the file for each that is about a place in one.
fn explain(diagnostics: &[BuildDiagnostic]) -> String {
    let messages = diagnostics.iter().map(|it| {
        let details = it.to_diagnostic();
        match details.get_primary_location() {
            Some(_) => details.convert_to_string(false),
            None => it.to_string(),
        }
    });
    messages.collect::<Vec<_>>().join("\n")
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;
    use crate::test_support::project;

    /// A Tailwind that answers with a file of the project, and minifies what it reads by taking out
    /// the spaces.
    fn tailwind(root: &Path) -> tailwind::Cli {
        let cli = root.join("tailwind");
        fs::write(&cli, "#!/bin/sh\ncase \"$*\" in\n'--input styles/app.css --map') cat styles/app.css ;;\n'--input - --minify') tr -d ' ' ;;\n*) exit 1 ;;\nesac\n").unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        tailwind::Cli::at(cli)
    }

    #[tokio::test]
    async fn one_run_makes_scripts_styles_and_their_files() {
        let dir = project(&[
            ("styles/app.css", ".a { src: url(./fonts/a.woff2) }"),
            ("styles/fonts/a.woff2", "font"),
            ("elements/image-zoom.ts", "console.log('zoom')"),
        ]);
        let root = dir.path();
        let built = bundle(root, tailwind(root), Mode::Build).await.unwrap();
        let find = |start: &str, end: &str| {
            let mut names = built.files.keys();
            let name = names.find(|it| it.starts_with(start) && it.ends_with(end));
            name.unwrap_or_else(|| panic!("no {start}…{end} in {:?}", built.files.keys()))
        };
        let font = find("a-", ".woff2");
        assert_eq!(built.files[font], b"font");
        assert_eq!(&built.style, find("app-", ".css"));
        let css = String::from_utf8(built.files[&built.style].clone()).unwrap();
        assert!(
            css.starts_with(&format!(
                ".a{{src:url(\"/assets/{font}\")}}\n.funkyt-progress{{"
            )),
            "{css}"
        );
        assert_eq!(&built.entry, find("main-", ".js"));
        find("image-zoom-", ".js");

        let dev = bundle(root, tailwind(root), Mode::Dev).await.unwrap();
        assert_eq!(
            (dev.entry.as_str(), dev.style.as_str()),
            ("main.js", "app.css")
        );
        assert!(dev.files.contains_key("main.js.map"));
        assert!(dev.files["app.css"].starts_with(b".a { src: url(\"/assets/a-"));

        fs::write(root.join("styles/app.css"), ".b{color:red}").unwrap();
        let restyled = bundle(root, tailwind(root), Mode::Dev).await.unwrap();
        assert!(dev.same_scripts(&restyled) && !dev.same_style(&restyled));
        fs::write(root.join("elements/image-zoom.ts"), "console.log('new')").unwrap();
        let rescripted = bundle(root, tailwind(root), Mode::Dev).await.unwrap();
        assert!(!restyled.same_scripts(&rescripted) && restyled.same_style(&rescripted));
    }

    #[tokio::test]
    async fn a_broken_script_is_shown_with_its_line() {
        let dir = project(&[
            ("styles/app.css", ""),
            ("elements/image-zoom.ts", "const a = 1\nconst b = ;\n"),
        ]);
        let error = bundle(dir.path(), tailwind(dir.path()), Mode::Build)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("elements/image-zoom.ts:2:11") && error.contains("const b = ;"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_missing_file_of_the_stylesheet_is_an_error() {
        let dir = project(&[("styles/app.css", ".a{src:url(./gone.woff2)}")]);
        let error = bundle(dir.path(), tailwind(dir.path()), Mode::Build)
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("url(./gone.woff2)"),
            "{error:#}"
        );
    }
}

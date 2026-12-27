//! funkyt: a static site generator with a client runtime built in. Pages are Jinja templates,
//! copy is ICU MessageFormat in every language, styles are Tailwind, and interactive parts are
//! web components the runtime loads where they appear.

mod assets;
mod config;
mod dev;
mod highlight;
mod html;
mod i18n;
mod icons;
mod output;
mod project;
mod render;
mod scaffold;
mod shoot;
#[cfg(test)]
mod test_support;

use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};

use crate::{
    assets::{Assets, BASE},
    output::{STATIC, is_file},
    project::Project,
    render::Frame,
};

#[derive(Parser)]
#[command(
    version,
    about = "A static site generator with a client runtime built in"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the site, rendering each page on request, and update open pages on every change.
    Dev {
        #[arg(long)]
        port: Option<u16>,
    },
    /// Write the site into dist/.
    Build,
    /// Render every page in every language and check the links, the messages and the shots.
    Check,
    /// Photograph the pages funkyt.toml's [[shoot]] entries name, with `funkyt dev` running.
    Shoot {
        /// Only take the pictures that are missing or out of date.
        #[arg(long)]
        changed: bool,
    },
    /// Make a new project in a folder.
    New { folder: PathBuf },
    /// Print the HTML of the page at a URL, or of the page for paths that are none.
    Render { url: String },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Dev { port } => dev::run(config::find_root()?, port).await,
        Command::Build => output::build(&Project::load(&config::find_root()?)?).await,
        Command::Check => check(&Project::load(&config::find_root()?)?),
        Command::Shoot { changed } => shoot::shoot(&Project::load(&config::find_root()?)?, changed),
        Command::New { folder } => scaffold::new(&folder),
        Command::Render { url } => render(&Project::load(&config::find_root()?)?, &url),
    }
}

fn render(project: &Project, url: &str) -> anyhow::Result<()> {
    let config = project.config();
    let (locale, path) = if config.locales.len() == 1 {
        (0, url)
    } else {
        config
            .split_locale(url)
            .with_context(|| format!("{url} isn't under a language's prefix"))?
    };
    let page = project
        .page(path)
        .or_else(|| project.not_found())
        .with_context(|| format!("{url} is no page, and there is no 404 page"))?;
    let head = Assets::placeholder().head(config, false);
    print!(
        "{}",
        project.render(
            page,
            locale,
            &Frame {
                head: &head,
                dev: false
            }
        )?
    );
    Ok(())
}

fn check(project: &Project) -> anyhow::Result<()> {
    let head = Assets::placeholder().head(project.config(), false);
    let rendered = output::render_all(project, &head)?;
    let statics = project.root.join(STATIC);
    output::check_links(project, &rendered, &|path| {
        path.starts_with(BASE) || is_file(&statics, path)
    })?;
    shoot::verify(project)?;
    println!(
        "Checked {}",
        output::pages_in_languages(rendered.len(), project.config().locales.len())
    );
    Ok(())
}

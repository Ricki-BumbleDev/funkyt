//! `funkyt new`: a small project to start from.

use std::{fs, path::Path};

use anyhow::{Context, ensure};

const FILES: [(&str, &str); 10] = [
    ("funkyt.toml", include_str!("../scaffold/funkyt.toml")),
    (".gitignore", include_str!("../scaffold/gitignore")),
    ("tsconfig.json", include_str!("../scaffold/tsconfig.json")),
    (
        "locales/en.json",
        include_str!("../scaffold/locales/en.json"),
    ),
    (
        "templates/layout.html",
        include_str!("../scaffold/templates/layout.html"),
    ),
    (
        "pages/index.html",
        include_str!("../scaffold/pages/index.html"),
    ),
    ("pages/404.html", include_str!("../scaffold/pages/404.html")),
    ("styles/app.css", include_str!("../scaffold/styles/app.css")),
    (
        "elements/click-counter.ts",
        include_str!("../scaffold/elements/click-counter.ts"),
    ),
    (
        "static/favicon.svg",
        include_str!("../scaffold/static/favicon.svg"),
    ),
];

pub fn new(folder: &Path) -> anyhow::Result<()> {
    ensure!(
        !folder.exists() || fs::read_dir(folder)?.next().is_none(),
        "{} isn't empty",
        folder.display()
    );
    for (name, text) in FILES {
        let path = folder.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    }
    println!(
        "Made a project in {}. Run `funkyt dev` in it.",
        folder.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assets::Assets, output, project::Project};

    #[test]
    fn a_new_project_renders_and_checks() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("site");
        new(&folder).unwrap();
        let project = Project::load(&folder).unwrap();
        let head = Assets::placeholder().head(project.config(), false);
        let rendered = output::render_all(&project, &head).unwrap();
        assert_eq!(rendered.len(), 2);
        let home = rendered
            .iter()
            .find(|it| it.url.as_deref() == Some("/"))
            .unwrap();
        assert!(home.html.contains("<p class=\"mt-6 text-lg text-stone-600\">This page is made with <strong>funkyt</strong>.</p>"), "{}", home.html);
        assert!(new(&folder).is_err());
    }
}

//! The client runtime, built into funkyt and written into a project's `.funkyt/runtime/` for
//! Rolldown to bundle with its elements, and for editors to find `funkyt`'s types.

use std::{fs, path::Path};

use anyhow::{Context, ensure};

use crate::project;

const FILES: [(&str, &str); 12] = [
    ("main.ts", include_str!("../../runtime/main.ts")),
    ("index.ts", include_str!("../../runtime/index.ts")),
    ("elements.ts", include_str!("../../runtime/elements.ts")),
    ("head.ts", include_str!("../../runtime/head.ts")),
    ("island.ts", include_str!("../../runtime/island.ts")),
    ("navigation.ts", include_str!("../../runtime/navigation.ts")),
    ("prefetch.ts", include_str!("../../runtime/prefetch.ts")),
    ("progress.ts", include_str!("../../runtime/progress.ts")),
    ("urls.ts", include_str!("../../runtime/urls.ts")),
    ("idiomorph.js", include_str!("../../runtime/idiomorph.js")),
    (
        "idiomorph.d.ts",
        include_str!("../../runtime/idiomorph.d.ts"),
    ),
    ("islands.ts", include_str!("../../runtime/islands.ts")),
];

/// What the runtime puts into the stylesheet: its progress bar.
pub const CSS: &str = include_str!("../../runtime/funkyt.css");

pub const FOLDER: &str = ".funkyt/runtime";

/// Writes the runtime, with `islands.ts` loading each element in `elements/`.
pub fn write(root: &Path) -> anyhow::Result<()> {
    let folder = root.join(FOLDER);
    fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    for (name, text) in FILES {
        let text = if name == "islands.ts" {
            islands(root)?
        } else {
            text.to_owned()
        };
        let path = folder.join(name);
        if fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
        }
    }
    Ok(())
}

/// Every `elements/<tag>.ts` defines the element `<tag>` and becomes a chunk of its own.
fn islands(root: &Path) -> anyhow::Result<String> {
    let mut text =
        String::from("export const loaders: Record<string, () => Promise<unknown>> = {\n");
    for extension in ["ts", "js"] {
        for path in project::files(&root.join("elements"), extension)? {
            let relative = path.strip_prefix(root.join("elements"))?;
            if relative.components().count() > 1 {
                continue;
            }
            let tag = relative
                .file_stem()
                .and_then(|it| it.to_str())
                .context("an element's file name isn't UTF-8")?;
            ensure!(
                tag.contains('-')
                    && tag
                        .chars()
                        .all(|it| it.is_ascii_lowercase() || it.is_ascii_digit() || it == '-'),
                "elements/{tag}.{extension}: an element's name is lowercase with a hyphen, like image-zoom"
            );
            text.push_str(&format!(
                "  {tag:?}: () => import('../../elements/{tag}.{extension}'),\n"
            ));
        }
    }
    text.push_str("}\n");
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::project;

    #[test]
    fn every_element_gets_a_loader() {
        let dir = project(&[
            ("elements/image-zoom.ts", ""),
            ("elements/map-view.js", ""),
            ("elements/lib/helper.ts", ""),
        ]);
        assert_eq!(
            islands(dir.path()).unwrap(),
            "export const loaders: Record<string, () => Promise<unknown>> = {\n  \"image-zoom\": () => import('../../elements/image-zoom.ts'),\n  \"map-view\": () => import('../../elements/map-view.js'),\n}\n"
        );
        let dir = project(&[("elements/Zoom.ts", "")]);
        assert!(islands(dir.path()).is_err());
    }
}

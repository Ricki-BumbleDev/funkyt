//! Font Awesome Free, built in: `icon("star")` for a solid icon, `icon("regular/star")` and
//! `icon("brands/github")` for the others. A project's own `icons/<name>.svg` come first.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, LazyLock},
};

use anyhow::Context;

use crate::html;

static BUILT_IN: LazyLock<HashMap<&'static str, Icon>> = LazyLock::new(|| {
    include_str!("../vendor/fontawesome/icons.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let name = fields.next()?;
            let view_box = fields.next()?;
            let inner = fields.next()?;
            Some((
                name,
                Icon {
                    view_box: view_box.into(),
                    inner: inner.into(),
                },
            ))
        })
        .collect()
});

#[derive(Debug, Clone)]
pub struct Icon {
    view_box: Arc<str>,
    inner: Arc<str>,
}

#[derive(Debug, Default)]
pub struct Icons {
    own: HashMap<String, Icon>,
}

impl Icons {
    pub fn load(root: &Path) -> anyhow::Result<Self> {
        let folder = root.join("icons");
        let mut own = HashMap::new();
        let Ok(entries) = fs::read_dir(&folder) else {
            return Ok(Self { own });
        };
        for entry in entries {
            let path = entry?.path();
            let (Some(name), Some("svg")) = (
                path.file_stem().and_then(|it| it.to_str()),
                path.extension().and_then(|it| it.to_str()),
            ) else {
                continue;
            };
            let svg = fs::read_to_string(&path)?;
            let icon = parse(&svg).with_context(|| format!("reading {}", path.display()))?;
            own.insert(name.to_owned(), icon);
        }
        Ok(Self { own })
    }

    pub fn get(&self, name: &str) -> Option<&Icon> {
        self.own.get(name).or_else(|| BUILT_IN.get(name))
    }
}

/// An icon's viewBox and what its `<svg>` holds, without comments, and without `fill`s of
/// `currentColor`, so the paths take the `<svg>`'s fill.
fn parse(svg: &str) -> anyhow::Result<Icon> {
    let view_box = html::between(svg, r#"viewBox=""#, "\"").context("it has no viewBox")?;
    let open_end = svg.find('>').context("its <svg> isn't closed")? + 1;
    let close = svg.rfind("</svg>").context("it has no </svg>")?;
    let mut inner = svg[open_end..close].to_owned();
    while let Some(start) = inner.find("<!--") {
        let end = start
            + inner[start..]
                .find("-->")
                .context("a comment isn't closed")?
            + 3;
        inner.replace_range(start..end, "");
    }
    Ok(Icon {
        view_box: view_box.into(),
        inner: inner.replace(r#" fill="currentColor""#, "").trim().into(),
    })
}

impl Icon {
    /// The icon, inlined and hidden from screen readers. `class` sizes it and sets its fill,
    /// which is the text color without one. Font Awesome 7 icons may draw past their viewBox.
    pub fn render(&self, class: &str) -> String {
        format!(
            r#"<svg class="{}" viewBox="{}" overflow="visible" fill="currentColor" aria-hidden="true">{}</svg>"#,
            html::escaped(class),
            self.view_box,
            self.inner
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_icons() {
        let icons = Icons::default();
        let star = icons.get("star").unwrap().render("h-3 w-3");
        assert!(star.starts_with(
            r#"<svg class="h-3 w-3" viewBox="0 0 576 512" overflow="visible" fill="currentColor" aria-hidden="true"><path d="M309.5"#
        ));
        assert!(icons.get("brands/github").is_some());
        assert!(icons.get("regular/star").is_some());
        assert!(icons.get("no-such-icon").is_none());
    }

    #[test]
    fn own_icons_lose_comments_and_fills() {
        let icon = parse(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><!-- c --><path fill="currentColor" d="M0 0"/></svg>"#).unwrap();
        assert_eq!(&*icon.view_box, "0 0 10 10");
        assert_eq!(&*icon.inner, r#"<path d="M0 0"/>"#);
    }
}

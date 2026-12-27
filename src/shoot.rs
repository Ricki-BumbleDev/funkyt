//! Photographs pages of the dev server into pictures under `static/` with a headless Chrome, as
//! `funkyt.toml`'s `[[shoot]]` entries say: share cards, app icons, a favicon. `funkyt.lock` keeps
//! a hash of what each of them shows, so `funkyt check` can tell which are out of date.

use std::{
    collections::BTreeMap,
    env, fs,
    io::Read,
    net::TcpStream,
    path::{self, Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, bail, ensure};
use serde_json::Value as Json;

use crate::{
    assets::fnv1a,
    config::Shot,
    html,
    output::{STATIC, is_file},
    project::Project,
    render::Frame,
};

pub const QUERY: &str = "funkyt-shoot";
const TIMEOUT: Duration = Duration::from_secs(30);
const LOCK: &str = "funkyt.lock";

/// A shot for one language and one entry of a list, with the placeholders filled in.
struct Expanded<'a> {
    shot: &'a Shot,
    page: String,
    file: String,
}

fn expand(project: &Project) -> anyhow::Result<Vec<Expanded<'_>>> {
    let config = project.config();
    let mut expanded = Vec::new();
    for shot in &config.shoot {
        let names = [placeholders(&shot.page), placeholders(&shot.file)].concat();
        let codes: Vec<&str> = if names.contains(&"locale") {
            config.locales.iter().map(|it| it.code.as_str()).collect()
        } else {
            vec![""]
        };
        let list = names.iter().find_map(|it| it.split_once('.'));
        let entries: Vec<Option<&Json>> = match list {
            Some((name, _)) => project
                .data
                .get(name)
                .and_then(Json::as_array)
                .with_context(|| format!("the shot {}: data has no list {name}", shot.file))?
                .iter()
                .map(Some)
                .collect(),
            None => vec![None],
        };
        for code in codes {
            for entry in &entries {
                let fill = |text: &str| -> anyhow::Result<String> {
                    let mut filled = text.to_owned();
                    for name in placeholders(text) {
                        let value = match name.split_once('.') {
                            None if name == "locale" => Some(code),
                            Some((it, field)) if list.is_some_and(|(list, _)| list == it) => {
                                entry.and_then(|entry| entry.get(field)?.as_str())
                            }
                            _ => None,
                        };
                        let value = value.with_context(|| {
                            format!("the shot {}: nothing to fill in for {{{name}}}", shot.file)
                        })?;
                        filled = filled.replace(&format!("{{{name}}}"), value);
                    }
                    Ok(filled)
                };
                expanded.push(Expanded {
                    shot,
                    page: fill(&shot.page)?,
                    file: fill(&shot.file)?,
                });
            }
        }
    }
    Ok(expanded)
}

/// The names between braces: `/{locale}/card#{posts.slug}` → `locale` and `posts.slug`.
fn placeholders(text: &str) -> Vec<&str> {
    text.split('{')
        .skip(1)
        .filter_map(|rest| rest.split_once('}'))
        .map(|(name, _)| name)
        .collect()
}

impl Expanded<'_> {
    /// A hash of the page's HTML, or of the element its fragment names, and of the files in
    /// `static/` it shows. A change in the styles alone doesn't change it.
    fn fingerprint(&self, project: &Project) -> anyhow::Result<String> {
        let config = project.config();
        let (path, fragment) = match self.page.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (self.page.as_str(), None),
        };
        let path = path.split('?').next().unwrap_or(path);
        let (locale, route) = if config.locales.len() == 1 {
            (0, path)
        } else {
            config
                .split_locale(path)
                .with_context(|| format!("{path} isn't under a language's prefix"))?
        };
        let page = project
            .page(route)
            .with_context(|| format!("{path} is no page"))?;
        let head = Frame {
            head: "",
            dev: false,
        };
        let html = project.render(page, locale, &head)?;
        let html = match fragment {
            Some(id) => html::element(&html, id).with_context(|| format!("{path} has no #{id}"))?,
            None => &html,
        };
        let statics = project.root.join(STATIC);
        let mut shown = html.as_bytes().to_vec();
        for source in html::attributes(html, "src") {
            let source = html::unescape(source);
            if is_file(&statics, &source) {
                shown.extend(fs::read(statics.join(source.trim_start_matches('/')))?);
            }
        }
        Ok(format!("{:016x}", fnv1a(&shown)))
    }

    /// What is wrong with the picture. One the lock doesn't know can't be told to be out of date.
    fn problem(&self, project: &Project, lock: &Lock) -> Option<String> {
        let path = Path::new(STATIC).join(&self.file);
        let Ok(bytes) = fs::read(project.root.join(&path)) else {
            return Some(format!("{} is missing", path.display()));
        };
        match (&self.shot.sizes, self.shot.size) {
            (Some(sizes), _) => {
                if bytes.get(..4) != Some(&[0, 0, 1, 0])
                    || bytes.get(4).map(|it| usize::from(*it)) != Some(sizes.len())
                {
                    return Some(format!(
                        "{} isn't an icon of {} pictures",
                        path.display(),
                        sizes.len()
                    ));
                }
            }
            (None, Some([width, height])) => {
                if picture_size(&bytes) != Some((width, height)) {
                    return Some(format!(
                        "{} isn't a picture of {width}×{height}",
                        path.display()
                    ));
                }
            }
            (None, None) => {}
        }
        let taken = lock.get(&self.file)?;
        match self.fingerprint(project) {
            Ok(now) if now == *taken => None,
            Ok(_) => Some(format!(
                "{} is out of date: {} has changed",
                path.display(),
                self.page
            )),
            Err(error) => Some(format!("{}: {error:#}", path.display())),
        }
    }
}

/// Per file under `static/`, the fingerprint of what it showed when it was taken.
type Lock = BTreeMap<String, String>;

fn read_lock(project: &Project) -> anyhow::Result<Lock> {
    let path = project.root.join(LOCK);
    if !path.is_file() {
        return Ok(Lock::new());
    }
    toml::from_str(&crate::project::read(&path)?).with_context(|| format!("in {LOCK}"))
}

fn write_lock(project: &Project, lock: &Lock) -> anyhow::Result<()> {
    let text = format!(
        "# Written by funkyt shoot, for funkyt check to tell which pictures are out of date.\n\n{}",
        toml::to_string(lock)?
    );
    fs::write(project.root.join(LOCK), text).with_context(|| format!("writing {LOCK}"))
}

pub fn shoot(project: &Project, changed: bool) -> anyhow::Result<()> {
    let all = expand(project)?;
    ensure!(!all.is_empty(), "funkyt.toml has no [[shoot]] entries");
    let mut lock = if changed {
        read_lock(project)?
    } else {
        Lock::new()
    };
    lock.retain(|file, _| all.iter().any(|it| it.file == *file));
    let shots: Vec<_> = all
        .iter()
        .filter(|it| !changed || it.problem(project, &lock).is_some())
        .collect();
    if shots.is_empty() {
        println!("Every picture is up to date");
        return write_lock(project, &lock);
    }

    let port = project.config().dev.port;
    TcpStream::connect(("127.0.0.1", port))
        .with_context(|| format!("nothing answers on port {port}: run `funkyt dev` first"))?;
    let camera = Camera {
        chrome: chrome()?,
        origin: format!("http://127.0.0.1:{port}"),
    };
    let scratch = project.root.join(".funkyt/shoot");
    for expanded in shots {
        let fingerprint = expanded.fingerprint(project)?;
        let output = project.root.join(STATIC).join(&expanded.file);
        match &expanded.shot.sizes {
            Some(sizes) => {
                let pngs = sizes
                    .iter()
                    .map(|side| {
                        let png = scratch.join(format!("{side}.png"));
                        camera.shoot(&expanded.page, &png, (*side, *side), 1.0)
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                fs::write(&output, ico(&pngs)?)?;
                println!("{}: {sizes:?}", output.display());
            }
            None => {
                let [width, height] = expanded.shot.size.context("a shot needs a size")?;
                camera.shoot(
                    &expanded.page,
                    &output,
                    (width, height),
                    expanded.shot.scale,
                )?;
            }
        }
        lock.insert(expanded.file.clone(), fingerprint);
    }
    write_lock(project, &lock)
}

/// What is wrong with the pictures the shots take, as `funkyt check` reports it.
pub fn verify(project: &Project) -> anyhow::Result<()> {
    let lock = read_lock(project)?;
    let problems: Vec<String> = expand(project)?
        .iter()
        .filter_map(|it| it.problem(project, &lock))
        .collect();
    ensure!(
        problems.is_empty(),
        "{}\nRun `funkyt shoot --changed`, with `funkyt dev` running.",
        problems.join("\n")
    );
    Ok(())
}

/// A picture's width and height. A JPEG states them, the height first, in the segment that starts
/// the image, after any number of others.
fn picture_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let Some(mut rest) = bytes.strip_prefix(&[0xff, 0xd8]) else {
        return png_size(bytes);
    };
    loop {
        let [0xff, marker, high, low, segment @ ..] = rest else {
            return None;
        };
        if let 0xc0..=0xc2 = marker {
            let side = |at: usize| {
                let side = segment.get(at..at + 2)?;
                Some(u32::from(u16::from_be_bytes(side.try_into().ok()?)))
            };
            return Some((side(3)?, side(1)?));
        }
        rest = rest.get(2 + usize::from(u16::from_be_bytes([*high, *low]))..)?;
    }
}

/// A PNG's width and height, which its header states 16 bytes in.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = png.get(16..24)?.split_at(4);
    Some((
        u32::from_be_bytes(width.try_into().ok()?),
        u32::from_be_bytes(height.try_into().ok()?),
    ))
}

/// An ICO file is a directory of pictures, and each of them may be a whole PNG.
fn ico(pngs: &[Vec<u8>]) -> anyhow::Result<Vec<u8>> {
    let count = u16::try_from(pngs.len())?;
    let mut ico = [0, 0, 1, 0].to_vec();
    ico.extend(count.to_le_bytes());
    let mut offset = 6 + 16 * u32::from(count);
    for png in pngs {
        let (width, height) = png_size(png).context("not a PNG")?;
        let length = u32::try_from(png.len())?;
        // a side of 256 is written as 0
        ico.extend([(width % 256) as u8, (height % 256) as u8, 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend(length.to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += length;
    }
    for png in pngs {
        ico.extend(png);
    }
    Ok(ico)
}

struct Camera {
    chrome: PathBuf,
    origin: String,
}

impl Camera {
    /// Photographs a page into a picture of `size`, laid out `scale` times smaller. Its file's
    /// name says whether it becomes a PNG or a JPEG.
    fn shoot(
        &self,
        page: &str,
        output: &Path,
        (width, height): (u32, u32),
        scale: f64,
    ) -> anyhow::Result<Vec<u8>> {
        if let Some(folder) = output.parent() {
            fs::create_dir_all(folder)?;
        }
        // the dev server leaves live reload out of pages asked for with the query
        let (path, fragment) = page.split_at(page.find('#').unwrap_or(page.len()));
        let separator = if path.contains('?') { '&' } else { '?' };
        let mut chrome = Command::new(&self.chrome)
            .args([
                "--headless",
                "--disable-gpu",
                "--hide-scrollbars",
                // what the page leaves unpainted stays transparent
                "--default-background-color=00000000",
                "--force-prefers-reduced-motion",
                // lets webfonts load before the shutter, with no wall-clock delay to guess at
                "--virtual-time-budget=5000",
            ])
            .arg(format!(
                "--window-size={},{}",
                f64::from(width) / scale,
                f64::from(height) / scale
            ))
            .arg(format!("--force-device-scale-factor={scale}"))
            .arg(format!(
                "--screenshot={}",
                path::absolute(output)?.display()
            ))
            .arg(format!("{}{path}{separator}{QUERY}{fragment}", self.origin))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", self.chrome.display()))?;
        let mut stderr = chrome.stderr.take().context("Chrome has no stderr")?;
        // read while Chrome runs, so a full pipe can't stall it
        let errors = thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            if let Some(status) = chrome.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = chrome.kill();
                let _ = chrome.wait();
                bail!(
                    "Chrome didn't photograph {page} within {} s: something on the page keeps loading",
                    TIMEOUT.as_secs()
                );
            }
            thread::sleep(Duration::from_millis(50));
        };
        ensure!(
            status.success(),
            "Chrome failed:\n{}",
            errors.join().unwrap_or_default()
        );

        let picture = fs::read(output).with_context(|| format!("reading {}", output.display()))?;
        let size = picture_size(&picture).context("Chrome wrote no picture")?;
        ensure!(
            size == (width, height),
            "{} came out {}×{} rather than {width}×{height}: the scale has to divide the size",
            output.display(),
            size.0,
            size.1
        );
        println!(
            "{}: {width}×{height}, {} kB",
            output.display(),
            picture.len().div_ceil(1024)
        );
        Ok(picture)
    }
}

/// `CHROME_BIN`, else Playwright's newest headless shell, else Chromium or Chrome.
fn chrome() -> anyhow::Result<PathBuf> {
    let children = |folder: &Path, prefix: &str| -> Vec<PathBuf> {
        fs::read_dir(folder)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
            .map(|entry| entry.path())
            .collect()
    };
    let playwright = dirs::cache_dir()
        .map(|cache| cache.join("ms-playwright"))
        .unwrap_or_default();
    let mut shells: Vec<PathBuf> = children(&playwright, "chromium_headless_shell-")
        .iter()
        .flat_map(|build| children(build, "chrome-headless-shell-"))
        .map(|folder| folder.join("chrome-headless-shell"))
        .collect();
    shells.sort();
    shells.reverse();

    env::var_os("CHROME_BIN")
        .map(PathBuf::from)
        .into_iter()
        .chain(shells)
        .chain([
            PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            PathBuf::from("/usr/bin/chromium"),
            PathBuf::from("/usr/bin/google-chrome"),
        ])
        .find(|path| path.is_file())
        .context("no Chrome found: install one, or set CHROME_BIN to its binary")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::project;

    const CONFIG: &str = "name = 'Shop'\norigin = 'https://shop.test'\n[[locales]]\ncode = 'en'\nname = 'English'\n[[locales]]\ncode = 'de'\nname = 'Deutsch'\n[[shoot]]\npage = '/{locale}/cards#{posts.slug}'\nfile = 'og/{locale}/{posts.slug}.jpg'\nsize = [1200, 630]\n";

    /// A JPEG of 1200×630, as far as its segments go: a comment, then the start of the image.
    const JPEG: [u8; 17] = [
        0xff, 0xd8, 0xff, 0xfe, 0, 4, 1, 2, 0xff, 0xc0, 0, 8, 8, 0x02, 0x76, 0x04, 0xb0,
    ];

    fn site() -> tempfile::TempDir {
        project(&[
            ("funkyt.toml", CONFIG),
            ("locales/en.json", "{}"),
            ("locales/de.json", "{}"),
            (
                "data/posts.yaml",
                "- slug: a\n  title: A\n- slug: b\n  title: B\n",
            ),
            (
                "pages/cards.html",
                "---\ndev: true\n---\n{% for post in data.posts %}<article id=\"{{ post.slug }}\"><h1>{{ post.title }}</h1><img src=\"/{{ post.slug }}.svg\"></article>{% endfor %}",
            ),
            ("static/a.svg", "<svg/>"),
        ])
    }

    #[test]
    fn a_shot_for_every_language_and_entry() {
        let dir = site();
        let loaded = Project::load(dir.path()).unwrap();
        let shots: Vec<_> = expand(&loaded)
            .unwrap()
            .into_iter()
            .map(|it| (it.page, it.file))
            .collect();
        let shot = |page: &str, file: &str| (page.to_owned(), file.to_owned());
        assert_eq!(
            shots,
            [
                shot("/en/cards#a", "og/en/a.jpg"),
                shot("/en/cards#b", "og/en/b.jpg"),
                shot("/de/cards#a", "og/de/a.jpg"),
                shot("/de/cards#b", "og/de/b.jpg"),
            ]
        );

        for (placeholder, message) in [
            ("{pages.slug}", "data has no list pages"),
            ("{posts.name}", "nothing to fill in for {posts.name}"),
            ("{slug}", "nothing to fill in for {slug}"),
        ] {
            let config = CONFIG.replace("{posts.slug}", placeholder);
            fs::write(dir.path().join("funkyt.toml"), config).unwrap();
            let project = Project::load(dir.path()).unwrap();
            let error = expand(&project).err().unwrap().to_string();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn a_picture_is_out_of_date_once_what_it_shows_has_changed() {
        let dir = site();
        let problems = |lock: &Lock| -> Vec<String> {
            let project = Project::load(dir.path()).unwrap();
            let shots = expand(&project).unwrap();
            shots
                .iter()
                .filter_map(|it| it.problem(&project, lock))
                .collect()
        };
        assert_eq!(problems(&Lock::new()).len(), 4);

        for file in ["en/a", "en/b", "de/a", "de/b"] {
            let path = dir.path().join(format!("static/og/{file}.jpg"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, JPEG).unwrap();
        }
        assert!(problems(&Lock::new()).is_empty());

        let project = Project::load(dir.path()).unwrap();
        let lock: Lock = expand(&project)
            .unwrap()
            .iter()
            .map(|it| (it.file.clone(), it.fingerprint(&project).unwrap()))
            .collect();
        write_lock(&project, &lock).unwrap();
        assert_eq!(read_lock(&project).unwrap(), lock);
        assert!(problems(&lock).is_empty());

        fs::write(dir.path().join("static/a.svg"), "<svg></svg>").unwrap();
        let found = problems(&lock);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].ends_with("og/en/a.jpg is out of date: /en/cards#a has changed"),
            "{found:?}"
        );

        fs::write(
            dir.path().join("data/posts.yaml"),
            "- slug: a\n  title: A\n- slug: b\n  title: C\n",
        )
        .unwrap();
        assert_eq!(problems(&lock).len(), 4);
    }

    #[test]
    fn sizes_of_pictures() {
        assert_eq!(picture_size(&JPEG), Some((1200, 630)));
        assert_eq!(picture_size(&JPEG[..10]), None);
        assert_eq!(picture_size(b"<svg/>"), None);
    }

    #[test]
    fn an_ico_points_to_each_of_its_pngs() {
        let png = |side: u8, filler: u8| {
            let mut png = vec![filler; 24];
            png[16..24].copy_from_slice(&[0, 0, 0, side, 0, 0, 0, side]);
            png
        };
        let ico = ico(&[png(16, 1), png(32, 2)]).unwrap();
        assert_eq!(ico[..6], [0, 0, 1, 0, 2, 0]);
        // the second entry: 32×32, its PNG after the header, both entries and the first PNG
        assert_eq!(ico[22..24], [32, 32]);
        assert_eq!(ico[34..38], (6 + 2 * 16 + 24u32).to_le_bytes());
        assert_eq!(ico[6 + 2 * 16 + 24], 2);
    }
}

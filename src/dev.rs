//! The dev server: renders a page on each request with the templates as they are on disk, serves
//! the bundle, and tells open pages over server-sent events when something changed: a page morphs
//! in its new markup, a stylesheet is swapped, and changed scripts reload the page. It answers
//! paths the way the host does with the build's redirects.

use std::{
    collections::BTreeSet,
    convert::Infallible,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::Duration,
};

use anyhow::Context;
use axum::{
    Router,
    extract::{self, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{
        Html, IntoResponse, Redirect, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::get,
};
use notify::{RecursiveMode, Watcher};
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc},
};
use tokio_stream::{StreamExt, wrappers::BroadcastStream};

use crate::{
    assets::{Assets, Mode},
    config::{self, Config, Host},
    html,
    output::{STATIC, is_file},
    project::Project,
    render::Frame,
    shoot,
};

const WATCHED: [&str; 9] = [
    "pages",
    "templates",
    "content",
    "data",
    "locales",
    "icons",
    "static",
    "elements",
    "styles",
];

struct Dev {
    root: PathBuf,
    project: RwLock<Result<Arc<Project>, String>>,
    bundled: RwLock<Bundled>,
    events: broadcast::Sender<&'static str>,
}

/// The assets as they were last bundled without an error, and the error since, if there is one.
#[derive(Default)]
struct Bundled {
    assets: Option<Arc<Assets>>,
    error: Option<String>,
}

pub async fn run(root: PathBuf, port: Option<u16>) -> anyhow::Result<()> {
    let config = Config::read(&root)?;
    let port = port.unwrap_or(config.dev.port);

    let dev = Arc::new(Dev {
        project: RwLock::new(load(&root).await),
        bundled: RwLock::default(),
        events: broadcast::channel(16).0,
        root: root.clone(),
    });
    bundle(&dev).await;

    let (sender, receiver) = mpsc::unbounded_channel();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event {
            for path in event.paths {
                let _ = sender.send(path);
            }
        }
    })?;
    watcher.watch(&root, RecursiveMode::NonRecursive)?;
    for name in WATCHED {
        let path = root.join(name);
        if path.is_dir() {
            watcher.watch(&path, RecursiveMode::Recursive)?;
        }
    }
    tokio::spawn(react(dev.clone(), receiver));

    let app = Router::new()
        .route("/_funkyt/events", get(events))
        .route("/assets/{*file}", get(asset))
        .fallback(get(answer))
        .with_state(dev);
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("listening on port {port}"))?;
    println!("funkyt dev: http://localhost:{port}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn load(root: &Path) -> Result<Arc<Project>, String> {
    let root = root.to_path_buf();
    let loaded = tokio::task::spawn_blocking(move || Project::load(&root)).await;
    match loaded {
        Ok(Ok(project)) => Ok(Arc::new(project)),
        Ok(Err(error)) => {
            eprintln!("{error:#}");
            Err(format!("{error:#}"))
        }
        Err(error) => Err(error.to_string()),
    }
}

/// What a new bundle changes for the pages that are open.
#[derive(Default)]
struct Changes {
    scripts: bool,
    style: bool,
    /// Pages show an error now, or no longer do.
    error: bool,
}

async fn bundle(dev: &Dev) -> Changes {
    let result = match Config::read(&dev.root) {
        Ok(config) => Assets::bundle(&dev.root, &config, Mode::Dev).await,
        Err(error) => Err(error),
    };
    let mut bundled = dev.bundled.write().unwrap_or_else(|it| it.into_inner());
    match result {
        Ok(assets) => {
            let old = bundled.assets.replace(Arc::new(assets));
            let new = bundled.assets.as_ref();
            let differ = |same: fn(&Assets, &Assets) -> bool| {
                old.as_ref()
                    .zip(new)
                    .is_none_or(|(old, new)| !same(old, new))
            };
            Changes {
                scripts: differ(Assets::same_scripts),
                style: differ(Assets::same_style),
                error: bundled.error.take().is_some(),
            }
        }
        Err(error) => {
            eprintln!("{error:#}");
            bundled.error = Some(format!("{error:#}"));
            Changes {
                error: true,
                ..Changes::default()
            }
        }
    }
}

/// Waits for changes to settle, then does what they call for.
async fn react(dev: Arc<Dev>, mut receiver: mpsc::UnboundedReceiver<PathBuf>) {
    let root = dev.root.clone();
    while let Some(first) = receiver.recv().await {
        let mut paths = BTreeSet::from([first]);
        while let Ok(Some(path)) =
            tokio::time::timeout(Duration::from_millis(60), receiver.recv()).await
        {
            paths.insert(path);
        }
        let under = |name: &str| paths.iter().any(|path| path.starts_with(root.join(name)));
        let config = paths.contains(&root.join(config::FILE));
        let content = WATCHED
            .iter()
            .filter(|name| !matches!(**name, "elements" | "styles"))
            .any(|name| under(name));

        if config || content {
            let project = load(&root).await;
            *dev.project.write().unwrap_or_else(|it| it.into_inner()) = project;
        }
        // Tailwind finds the class names in any of them.
        let changes = if config || WATCHED.iter().any(|name| *name != "static" && under(name)) {
            bundle(&dev).await
        } else {
            Changes::default()
        };
        if config || changes.scripts {
            let _ = dev.events.send("reload");
            continue;
        }
        if changes.style {
            let _ = dev.events.send("css");
        }
        if content || changes.error {
            let _ = dev.events.send("refresh");
        }
    }
}

/// The data repeats the name because browsers drop an event without any.
fn message(name: &str) -> Event {
    Event::default().event(name).data(name)
}

async fn events(State(dev): State<Arc<Dev>>) -> impl IntoResponse {
    let stream = BroadcastStream::new(dev.events.subscribe())
        .filter_map(|event| event.ok().map(|name| Ok::<_, Infallible>(message(name))));
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn asset(
    State(dev): State<Arc<Dev>>,
    extract::Path(file): extract::Path<String>,
) -> Response {
    let bundled = dev.bundled.read().unwrap_or_else(|it| it.into_inner());
    let assets = bundled.assets.as_ref();
    match assets.and_then(|assets| assets.files.get(&file)) {
        Some(bytes) => {
            let caching = (header::CACHE_CONTROL, "no-cache");
            ([caching], typed(Path::new(&file), bytes.clone())).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn answer(State(dev): State<Arc<Dev>>, uri: Uri, headers: HeaderMap) -> Response {
    let project = dev
        .project
        .read()
        .unwrap_or_else(|it| it.into_inner())
        .clone();
    let live = !photographed(&uri);
    let project = match project {
        Ok(project) => project,
        Err(error) => return failure(&dev, None, 0, &error, live),
    };
    let path = uri.path();
    let config = project.config();
    if config.locales.len() == 1 {
        if let Some(page) = project.page(path) {
            return render(&dev, &project, page, 0, StatusCode::OK, live);
        }
        if let Some(file) = file_response(&dev.root.join(STATIC), path) {
            return file;
        }
        return not_found(&dev, &project, 0, live);
    }

    if let Some((locale, rest)) = config.split_locale(path) {
        if rest.is_empty() {
            return Redirect::permanent(&format!("{path}/")).into_response();
        }
        return match project.page(rest) {
            Some(page) => render(&dev, &project, page, locale, StatusCode::OK, live),
            None => not_found(&dev, &project, locale, live),
        };
    }
    if let Some(file) = file_response(&dev.root.join(STATIC), path) {
        return file;
    }
    let locale = preferred(config, &headers);
    match project.page(path) {
        Some(_) => Redirect::to(&config.localized(locale, path)).into_response(),
        None => not_found(&dev, &project, locale, live),
    }
}

/// Whether `funkyt shoot` asked for the page. Chrome only takes the picture once nothing is
/// loading any more, so such a page mustn't open the connection that tells it about changes.
fn photographed(uri: &Uri) -> bool {
    uri.query()
        .is_some_and(|query| query.split('&').any(|it| it == shoot::QUERY))
}

/// The tags of the last bundle that worked.
fn head(dev: &Dev, config: &Config, live: bool) -> String {
    let bundled = dev.bundled.read().unwrap_or_else(|it| it.into_inner());
    let assets = bundled.assets.as_ref();
    assets.map_or_else(String::new, |assets| assets.head(config, live))
}

fn render(
    dev: &Dev,
    project: &Project,
    page: &crate::project::Page,
    locale: usize,
    status: StatusCode,
    live: bool,
) -> Response {
    let bundled = dev.bundled.read().unwrap_or_else(|it| it.into_inner());
    let error = bundled.error.clone();
    drop(bundled);
    if let Some(error) = error {
        return failure(dev, Some(project), locale, &error, live);
    }
    let head = head(dev, project.config(), live);
    match project.render(
        page,
        locale,
        &Frame {
            head: &head,
            dev: true,
        },
    ) {
        Ok(html) => (status, Html(html)).into_response(),
        Err(error) => failure(dev, Some(project), locale, &format!("{error:#}"), live),
    }
}

fn not_found(dev: &Dev, project: &Project, locale: usize, live: bool) -> Response {
    match project.not_found() {
        Some(page) => render(dev, project, page, locale, StatusCode::NOT_FOUND, live),
        None => (StatusCode::NOT_FOUND, "No page here").into_response(),
    }
}

/// The error, on a page that still loads the runtime, so it morphs into the page once fixed.
fn failure(
    dev: &Dev,
    project: Option<&Project>,
    locale: usize,
    error: &str,
    live: bool,
) -> Response {
    let head = project
        .map(|project| head(dev, project.config(), live))
        .unwrap_or_default();
    let lang = project.map_or("en", |project| {
        project.config().locales[locale].code.as_str()
    });
    let html = format!(
        r#"<!DOCTYPE html><html lang="{lang}"><head><meta charset="utf-8"><title>funkyt: error</title>{head}</head><body style="margin:0;background:#1d1d1f"><pre style="margin:0;padding:2rem;min-height:100vh;box-sizing:border-box;color:#ffb4a8;font:13px/1.5 ui-monospace,monospace;white-space:pre-wrap">{}</pre></body></html>"#,
        html::escaped(error)
    );
    (StatusCode::INTERNAL_SERVER_ERROR, Html(html)).into_response()
}

/// The language the host redirects to: the cookie the runtime sets, or else the browser's.
fn preferred(config: &Config, headers: &HeaderMap) -> usize {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let from_cookie = (config.host == Some(Host::Netlify))
        .then(|| header(header::COOKIE))
        .flatten()
        .and_then(|cookies| {
            cookies
                .split(';')
                .find_map(|cookie| cookie.trim().strip_prefix("nf_lang="))
        })
        .and_then(|code| config.locales.iter().position(|it| it.code == code));
    from_cookie.unwrap_or_else(|| negotiate(config, header(header::ACCEPT_LANGUAGE).unwrap_or("")))
}

/// The language an `Accept-Language` header prefers, or the default.
fn negotiate(config: &Config, accept_language: &str) -> usize {
    let mut ranges: Vec<(&str, f32)> = accept_language
        .split(',')
        .filter_map(|range| {
            let mut parts = range.split(';');
            let tag = parts.next()?.trim();
            let quality = parts
                .find_map(|param| param.trim().strip_prefix("q="))
                .map_or(Some(1.0), |q| q.parse().ok())?;
            (!tag.is_empty() && quality > 0.0).then_some((tag, quality))
        })
        .collect();
    ranges.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranges
        .into_iter()
        .find_map(|(tag, _)| {
            let language = tag.split('-').next()?.to_ascii_lowercase();
            config.locales.iter().position(|it| it.code == language)
        })
        .unwrap_or(0)
}

fn file_response(folder: &Path, path: &str) -> Option<Response> {
    if !is_file(folder, path) {
        return None;
    }
    let file = folder.join(path.trim_start_matches('/'));
    let bytes = fs::read(&file).ok()?;
    Some(typed(&file, bytes))
}

fn typed(file: &Path, bytes: Vec<u8>) -> Response {
    let content_type = content_type(file.extension().and_then(|it| it.to_str()).unwrap_or(""));
    ([(header::CONTENT_TYPE, content_type)], bytes).into_response()
}

fn content_type(extension: &str) -> &'static str {
    match extension {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(host: &str) -> Config {
        toml::from_str(&format!("name = 'T'\norigin = 'https://t.test'\n{host}\n[[locales]]\ncode = 'en'\nname = 'English'\n[[locales]]\ncode = 'de'\nname = 'Deutsch'\n")).unwrap()
    }

    #[test]
    fn locales_in_paths() {
        let config = config("");
        assert_eq!(config.split_locale("/de/features"), Some((1, "/features")));
        assert_eq!(config.split_locale("/en/"), Some((0, "/")));
        assert_eq!(config.split_locale("/en"), Some((0, "")));
        assert_eq!(config.split_locale("/features"), None);
        assert_eq!(config.split_locale("/"), None);
    }

    #[test]
    fn shots_are_not_live() {
        let uri = |text: &str| text.parse::<Uri>().unwrap();
        assert!(photographed(&uri("/en/dev/card?funkyt-shoot")));
        assert!(photographed(&uri("/en/dev/card?a=1&funkyt-shoot")));
        assert!(!photographed(&uri("/en/dev/card")));
        assert!(!photographed(&uri("/en/dev/card?funkyt-shooting")));
    }

    #[tokio::test]
    async fn events_carry_data() {
        let stream = tokio_stream::once(Ok::<_, Infallible>(message("refresh")));
        let body = Sse::new(stream).into_response().into_body();
        let bytes = axum::body::to_bytes(body, 1024).await.unwrap();
        assert_eq!(bytes, "event: refresh\ndata: refresh\n\n");
    }

    #[test]
    fn negotiation() {
        let config = config("");
        for (header, want) in [
            ("", 0),
            ("de-DE,de;q=0.9,en;q=0.8", 1),
            ("fr-FR,fr;q=0.9,de;q=0.5", 1),
            ("en-GB,de;q=0.9", 0),
            ("de;q=0.5,en;q=0.8", 0),
            ("fr", 0),
            ("de;q=0", 0),
        ] {
            assert_eq!(negotiate(&config, header), want, "{header}");
        }
    }

    #[test]
    fn the_cookie_comes_before_the_browser_on_netlify() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_LANGUAGE, "de-DE,de;q=0.9".parse().unwrap());
        headers.insert(header::COOKIE, "a=1; nf_lang=en".parse().unwrap());
        assert_eq!(preferred(&config("host = 'netlify'"), &headers), 0);
        assert_eq!(preferred(&config(""), &headers), 1);
    }
}

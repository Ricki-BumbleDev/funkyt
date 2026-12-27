//! Tailwind's standalone CLI, which funkyt downloads once per version into the user's cache.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, bail, ensure};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

pub const VERSION: &str = "4.3.5";

/// The checksums of `VERSION`'s binaries, from its release.
const CHECKSUMS: [(&str, &str); 7] = [
    (
        "linux-arm64",
        "ffcd0d21dbd7c605dc12743ff0c0b47debc963c86b399674084c1c8f2c96ecad",
    ),
    (
        "linux-arm64-musl",
        "564dad3028c029b0c69042c66a7a79873ed7289b73fcb7b37973fbf79cb9a32f",
    ),
    (
        "linux-x64",
        "e47695cee3f0d90623a91f3939b08bdee610eb5ad99340adff9d4145b284d6cc",
    ),
    (
        "linux-x64-musl",
        "bb050edd13f15006d872a9bb1772b908618a8df6806d30bf095cba26a09e640b",
    ),
    (
        "macos-arm64",
        "f3f4f5d1727e2b693b8f1c9a1492b5dd87008c86ea286bee1589cb458e6235fc",
    ),
    (
        "macos-x64",
        "a63702686a3ed048b3135d84a73be49ea9d47f880c9b20e54b3ef60934ad8cdf",
    ),
    (
        "windows-x64.exe",
        "2803583268c53f4713e89943e211081fddb186c0a4a7d07b5c342c6ae853ec95",
    ),
];

fn platform() -> anyhow::Result<&'static str> {
    Ok(match (env::consts::OS, env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", "x86_64") => "macos-x64",
        ("linux", "aarch64") if cfg!(target_env = "musl") => "linux-arm64-musl",
        ("linux", "aarch64") => "linux-arm64",
        ("linux", "x86_64") if cfg!(target_env = "musl") => "linux-x64-musl",
        ("linux", "x86_64") => "linux-x64",
        ("windows", "x86_64") => "windows-x64.exe",
        (os, arch) => bail!("Tailwind has no standalone CLI for {os} on {arch}"),
    })
}

#[derive(Debug)]
pub struct Cli(PathBuf);

impl Cli {
    /// The Tailwind CLI of the version, downloaded on first use. `FUNKYT_TAILWIND` points to another.
    pub fn get(version: &str) -> anyhow::Result<Self> {
        if let Some(path) = env::var_os("FUNKYT_TAILWIND") {
            return Ok(Self(PathBuf::from(path)));
        }
        let platform = platform()?;
        let cache = dirs::cache_dir()
            .context("there is no cache folder to keep Tailwind in")?
            .join("funkyt");
        let binary = cache.join(format!("tailwindcss-{version}-{platform}"));
        if binary.is_file() {
            return Ok(Self(binary));
        }
        fs::create_dir_all(&cache)?;
        let release =
            format!("https://github.com/tailwindlabs/tailwindcss/releases/download/v{version}");
        println!("Downloading Tailwind {version}…");
        let download = cache.join(format!(".tailwindcss-{version}-{platform}.download"));
        curl(&format!("{release}/tailwindcss-{platform}"), &download)?;

        let expected = match CHECKSUMS.iter().find(|(it, _)| *it == platform) {
            Some((_, sum)) if version == VERSION => (*sum).to_owned(),
            _ => {
                let sums = cache.join(format!(".tailwindcss-{version}-sha256sums.txt"));
                curl(&format!("{release}/sha256sums.txt"), &sums)?;
                let text = fs::read_to_string(&sums)?;
                let _ = fs::remove_file(&sums);
                text.lines()
                    .find_map(|line| {
                        let (sum, file) = line.split_once("  ")?;
                        (file.trim_start_matches("./") == format!("tailwindcss-{platform}"))
                            .then(|| sum.to_owned())
                    })
                    .with_context(|| {
                        format!("Tailwind {version} lists no checksum for {platform}")
                    })?
            }
        };
        let actual: String = Sha256::digest(fs::read(&download)?)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if actual != expected {
            let _ = fs::remove_file(&download);
            bail!("the Tailwind download's checksum is {actual}, not {expected}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&download, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&download, &binary)?;
        Ok(Self(binary))
    }

    #[cfg(test)]
    pub fn at(path: PathBuf) -> Self {
        Self(path)
    }

    /// The stylesheet Tailwind makes of the input, followed by its source map in a comment.
    pub async fn compile(&self, root: &Path, input: &str) -> anyhow::Result<String> {
        self.run(root, &["--input", input, "--map"], "").await
    }

    /// The compiled stylesheet, minified. Without a source map, because Tailwind's is wrong for a
    /// minified stylesheet as soon as a character in it isn't ASCII.
    pub async fn minify(&self, root: &Path, css: &str) -> anyhow::Result<String> {
        self.run(root, &["--input", "-", "--minify"], css).await
    }

    async fn run(&self, root: &Path, arguments: &[&str], input: &str) -> anyhow::Result<String> {
        let running = || format!("running {}", self.0.display());
        let mut child = tokio::process::Command::new(&self.0)
            .current_dir(root)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(running)?;
        let mut stdin = child.stdin.take().context("Tailwind has no stdin")?;
        // written while the output is read, so that full pipes can't stall either side; if Tailwind
        // quits before it has read everything, its status says why
        let write = async move {
            let _ = stdin.write_all(input.as_bytes()).await;
        };
        let ((), result) = tokio::join!(write, child.wait_with_output());
        let result = result.with_context(running)?;
        ensure!(
            result.status.success(),
            "Tailwind failed:\n{}",
            uncolored(&String::from_utf8_lossy(&result.stderr))
        );
        String::from_utf8(result.stdout).context("Tailwind's stylesheet isn't UTF-8")
    }
}

/// Tailwind colors its errors even where it doesn't write to a terminal.
fn uncolored(text: &str) -> String {
    let mut parts = text.split("\x1b[");
    let start = parts.next().unwrap_or_default().to_owned();
    parts.fold(start, |all, part| {
        all + part.split_once('m').map_or("", |(_, rest)| rest)
    })
}

fn curl(url: &str, to: &Path) -> anyhow::Result<()> {
    let status = Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--retry",
            "2",
            "--output",
        ])
        .arg(to)
        .arg(url)
        .status()
        .context("running curl to download Tailwind")?;
    ensure!(status.success(), "downloading {url} failed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_lose_their_colors() {
        assert_eq!(
            uncolored("tailwindcss\n\x1b[31mError:\x1b[39m\n\x1b[2m│\x1b[22m gone"),
            "tailwindcss\nError:\n│ gone"
        );
    }
}

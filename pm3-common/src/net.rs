//! Downloads over HTTPS, through `dsync-core`: several connections, resumed
//! after a break, with an optional SHA-256 the file must have. pm3 has no
//! other HTTP client for downloads and no `curl`.

use std::io::Read;
use std::path::{Path, PathBuf};

/// Why a download failed, with what may help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetError {
    pub message: String,
    pub hint: Option<String>,
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<dsync::Error> for NetError {
    fn from(e: dsync::Error) -> Self {
        Self {
            hint: e.hint().map(String::from),
            message: e.to_string(),
        }
    }
}

fn err(message: impl Into<String>) -> NetError {
    NetError {
        message: message.into(),
        hint: None,
    }
}

/// The settings of one download: `sha256` makes dsync check the file.
fn config(sha256: Option<&str>) -> Result<dsync::Config, NetError> {
    let mut cfg = dsync::Config::default();
    // Some vendors (dev.mysql.com) refuse a request whose only agent is dsync's.
    cfg.set(
        "header",
        concat!(
            "User-Agent: pm3/",
            env!("CARGO_PKG_VERSION"),
            " (+https://pm3.stegailo.com)"
        ),
    )?;
    if let Some(sum) = sha256 {
        cfg.set("digest", &format!("sha256:{sum}"))?;
    }
    Ok(cfg)
}

/// The file name a URL is saved under: its last path segment.
pub fn file_name(url: &str) -> Option<&str> {
    let path = url.split(['?', '#']).next()?;
    let name = path.rsplit('/').next()?;
    (!name.is_empty() && name != "." && name != "..").then_some(name)
}

fn check_url(url: &str) -> Result<&str, NetError> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1") {
        return Err(err(format!("'{url}' is not an https:// address")));
    }
    file_name(url).ok_or_else(|| err(format!("'{url}' names no file")))
}

fn finish(dir: &Path, name: &str, report: dsync::Report) -> Result<PathBuf, NetError> {
    if report.errors() > 0 {
        return Err(err(format!("the download of {name} had errors")));
    }
    let path = dir.join(name);
    if !path.is_file() {
        return Err(err(format!("the download left no file {}", path.display())));
    }
    Ok(path)
}

/// Downloads `url` into the directory `dir` and returns the file's path.
/// Blocks; starts a runtime of its own (for the CLI).
pub fn download(url: &str, dir: &Path, sha256: Option<&str>) -> Result<PathBuf, NetError> {
    let name = check_url(url)?;
    let report = dsync::sync(url, &dir.to_string_lossy(), &config(sha256)?)?;
    let path = finish(dir, name, report)?;
    verify(&path, sha256)?;
    Ok(path)
}

/// A multi-threaded runtime of its own for dsync's work: parts of dsync
/// call `block_in_place`, which a current-thread runtime (the daemon's)
/// does not allow.
fn dsync_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("pm3-dsync")
            .enable_all()
            .build()
            .expect("a runtime for dsync")
    })
}

/// Runs `f` (dsync's work) on [`dsync_runtime`] and waits for it from any runtime.
pub async fn on_dsync_runtime<F, T>(f: F) -> T
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    match dsync_runtime().spawn(f).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

/// [`download`] for async callers (the daemon).
pub async fn download_async(
    url: &str,
    dir: &Path,
    sha256: Option<&str>,
) -> Result<PathBuf, NetError> {
    let name = check_url(url)?.to_string();
    let cfg = config(sha256)?;
    let (u, d) = (url.to_string(), dir.to_string_lossy().into_owned());
    let report = on_dsync_runtime(async move { dsync::sync_async(&u, &d, &cfg).await }).await?;
    let path = finish(dir, &name, report)?;
    verify(&path, sha256)?;
    Ok(path)
}

/// Downloads a small text (an index, a release description) and returns it.
pub fn fetch_text(url: &str, scratch: &Path) -> Result<String, NetError> {
    let dir = scratch.join(format!("fetch-{}", unique()));
    std::fs::create_dir_all(&dir).map_err(|e| err(format!("{}: {e}", dir.display())))?;
    let out = download(url, &dir, None)
        .and_then(|p| std::fs::read_to_string(&p).map_err(|e| err(format!("{url}: {e}"))));
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// [`fetch_text`] on the caller's runtime.
pub async fn fetch_text_async(url: &str, scratch: &Path) -> Result<String, NetError> {
    let dir = scratch.join(format!("fetch-{}", unique()));
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| err(format!("{}: {e}", dir.display())))?;
    let out = match download_async(url, &dir, None).await {
        Ok(p) => tokio::fs::read_to_string(&p)
            .await
            .map_err(|e| err(format!("{url}: {e}"))),
        Err(e) => Err(e),
    };
    let _ = tokio::fs::remove_dir_all(&dir).await;
    out
}

/// A web page whose address names no file (`…/community/?version=8.4.6`):
/// dsync saves it under a name of its own, the only file of a fresh directory.
pub async fn fetch_page_async(url: &str, scratch: &Path) -> Result<String, NetError> {
    if !url.starts_with("https://") {
        return Err(err(format!("'{url}' is not an https:// address")));
    }
    let dir = scratch.join(format!("fetch-{}", unique()));
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| err(format!("{}: {e}", dir.display())))?;
    let out = async {
        let cfg = config(None)?;
        let (u, d) = (url.to_string(), dir.to_string_lossy().into_owned());
        let report = on_dsync_runtime(async move { dsync::sync_async(&u, &d, &cfg).await }).await?;
        if report.errors() > 0 {
            return Err(err(format!("the download of {url} had errors")));
        }
        let file = std::fs::read_dir(&dir)
            .map_err(|e| err(format!("{}: {e}", dir.display())))?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_file())
            .ok_or_else(|| err(format!("the download of {url} left no file")))?;
        let bytes = std::fs::read(&file).map_err(|e| err(format!("{url}: {e}")))?;
        // Some servers compress whatever the client says; pages need not be UTF-8.
        let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(&bytes[..])
                .read_to_end(&mut out)
                .map_err(|e| err(format!("{url}: {e}")))?;
            out
        } else {
            bytes
        };
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    out
}

fn unique() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// Checks the file against a SHA-256 written in hex (case ignored).
pub fn verify(path: &Path, sha256: Option<&str>) -> Result<(), NetError> {
    let Some(want) = sha256 else { return Ok(()) };
    let got = sha256_file(path).map_err(|e| err(format!("{}: {e}", path.display())))?;
    if got.eq_ignore_ascii_case(want.trim()) {
        Ok(())
    } else {
        Err(NetError {
            message: format!(
                "{} does not match its SHA-256 (expected {want}, got {got})",
                path.display()
            ),
            hint: Some("the download is not what was published; nothing was installed".into()),
        })
    }
}

/// SHA-256 of a file, in lowercase hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(hex(ctx.finish().as_ref()))
}

/// SHA-256 of bytes, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// The sum for `name` in a `SHA256SUMS` file (`<hex>  <name>` or `<hex> *<name>`).
pub fn sum_for<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let sum = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        let file = file.strip_prefix("./").unwrap_or(file);
        (file == name && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(sum)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_sums() {
        assert_eq!(
            file_name("https://x.org/a/pm3-linux-x86_64.tar.gz?x=1"),
            Some("pm3-linux-x86_64.tar.gz")
        );
        assert_eq!(file_name("https://x.org/a/"), None);
        let sums = format!(
            "{a}  pm3-linux-x86_64.tar.gz\n{b} *pm3-windows-x86_64.zip\nbad  x\n",
            a = "a".repeat(64),
            b = "B".repeat(64)
        );
        assert_eq!(
            sum_for(&sums, "pm3-linux-x86_64.tar.gz"),
            Some("a".repeat(64).as_str())
        );
        assert_eq!(
            sum_for(&sums, "pm3-windows-x86_64.zip"),
            Some("B".repeat(64).as_str())
        );
        assert_eq!(sum_for(&sums, "x"), None);
        assert!(check_url("ftp://x/y").is_err());
    }

    #[test]
    fn sha256_of_bytes_and_files() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let dir = std::env::temp_dir().join(format!("pm3-net-{}", unique()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("f");
        std::fs::write(&f, b"abc").unwrap();
        assert!(verify(&f, Some(&sha256_hex(b"abc").to_uppercase())).is_ok());
        assert!(verify(&f, Some(&"0".repeat(64))).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

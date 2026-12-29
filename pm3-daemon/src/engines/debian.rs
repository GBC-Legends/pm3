//! `.deb` packages without dpkg: repository indexes, checked against their
//! `Release` file, packages checked against the index, and unpacking into a
//! directory of pm3's own. Nothing is installed into the system.

use anyhow::{Context, anyhow, bail};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long a downloaded index is used before it is fetched again.
pub const INDEX_TTL: Duration = Duration::from_secs(6 * 3600);

/// One component of an apt repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub base: String,
    pub suite: String,
    pub component: String,
}

impl Repo {
    pub fn new(base: &str, suite: &str, component: &str) -> Self {
        Repo {
            base: base.trim_end_matches('/').to_string(),
            suite: suite.to_string(),
            component: component.to_string(),
        }
    }

    fn release_url(&self) -> String {
        format!("{}/dists/{}/Release", self.base, self.suite)
    }

    fn index_path(&self, arch: &str) -> String {
        format!("{}/binary-{arch}/Packages.gz", self.component)
    }

    /// A file name for the cached index.
    fn cache_name(&self, arch: &str) -> String {
        let host = self
            .base
            .trim_start_matches("https://")
            .replace(['/', ':'], "_");
        format!("{host}_{}_{}_{arch}.gz", self.suite, self.component)
    }
}

/// One package of an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pkg {
    pub name: String,
    pub version: String,
    /// Each entry: the alternatives (`a | b`), names only.
    pub depends: Vec<Vec<String>>,
    pub filename: String,
    pub sha256: String,
    pub size: u64,
    /// The repository it comes from.
    pub base: String,
}

impl Pkg {
    /// The version without the epoch and the Debian revision:
    /// `1:18.7-1.pgdg13+5` → `18.7`; `19~beta2-1` → `19beta2`.
    pub fn upstream(&self) -> String {
        upstream(&self.version)
    }

    pub fn url(&self) -> String {
        format!("{}/{}", self.base, self.filename)
    }
}

pub fn upstream(version: &str) -> String {
    let v = version.split_once(':').map_or(version, |(_, v)| v);
    let v = v.rsplit_once('-').map_or(v, |(u, _)| u);
    v.replace('~', "")
}

/// Reads a `Packages` index.
pub fn parse_packages(text: &str, base: &str) -> Vec<Pkg> {
    let mut out = Vec::new();
    for para in text.split("\n\n") {
        let mut f: HashMap<&str, &str> = HashMap::new();
        let mut last: Option<&str> = None;
        for line in para.lines() {
            if line.starts_with(' ') || line.starts_with('\t') {
                // Continuation lines (descriptions): not needed.
                let _ = last;
                continue;
            }
            if let Some((k, v)) = line.split_once(':') {
                f.insert(k, v.trim());
                last = Some(k);
            }
        }
        let (Some(name), Some(version), Some(filename), Some(sha)) = (
            f.get("Package"),
            f.get("Version"),
            f.get("Filename"),
            f.get("SHA256"),
        ) else {
            continue;
        };
        let mut depends = Vec::new();
        for key in ["Pre-Depends", "Depends"] {
            if let Some(d) = f.get(key) {
                depends.extend(parse_depends(d));
            }
        }
        out.push(Pkg {
            name: name.to_string(),
            version: version.to_string(),
            depends,
            filename: filename.to_string(),
            sha256: sha.to_string(),
            size: f.get("Size").and_then(|s| s.parse().ok()).unwrap_or(0),
            base: base.to_string(),
        });
    }
    out
}

/// `a (>= 1), b | c:any` → `[[a], [b, c]]`.
pub fn parse_depends(text: &str) -> Vec<Vec<String>> {
    text.split(',')
        .map(|alts| {
            alts.split('|')
                .map(|a| {
                    let name = a.trim().split([' ', '(']).next().unwrap_or("");
                    name.split(':').next().unwrap_or("").to_string()
                })
                .filter(|n| !n.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|alts| !alts.is_empty())
        .collect()
}

/// The SHA-256 of `path` (relative to `dists/SUITE/`) in a `Release` file.
pub fn release_sum(release: &str, path: &str) -> Option<String> {
    let mut inside = false;
    for line in release.lines() {
        if !line.starts_with(' ') {
            inside = line.trim_end() == "SHA256:";
            continue;
        }
        if inside {
            let mut parts = line.split_whitespace();
            let (Some(sum), Some(_size), Some(name)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if name == path && sum.len() == 64 {
                return Some(sum.to_ascii_lowercase());
            }
        }
    }
    None
}

/// Fetches (or takes from the cache) the index of `repo`, checked against
/// its `Release` file.
pub async fn index(repo: &Repo, arch: &str, cache: &Path) -> anyhow::Result<Vec<Pkg>> {
    tokio::fs::create_dir_all(cache).await?;
    let file = cache.join(repo.cache_name(arch));
    let fresh = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < INDEX_TTL);
    if !fresh {
        let release = pm3_common::net::fetch_text_async(&repo.release_url(), cache)
            .await
            .map_err(|e| anyhow!("{}: {e}", repo.release_url()))?;
        let path = repo.index_path(arch);
        let sum = release_sum(&release, &path).ok_or_else(|| {
            anyhow!(
                "{} lists no {path}; the repository has no packages for {arch}",
                repo.release_url()
            )
        })?;
        let url = format!("{}/dists/{}/{path}", repo.base, repo.suite);
        let tmp = cache.join(format!(".fetch-{}", std::process::id()));
        tokio::fs::create_dir_all(&tmp).await?;
        let got = pm3_common::net::download_async(&url, &tmp, Some(&sum))
            .await
            .map_err(|e| anyhow!("{url}: {e}"));
        let got = match got {
            Ok(p) => p,
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&tmp).await;
                return Err(e);
            }
        };
        tokio::fs::rename(&got, &file).await?;
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }
    let base = repo.base.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Pkg>> {
        let f = std::fs::File::open(&file)?;
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::io::BufReader::new(f))
            .read_to_string(&mut text)
            .with_context(|| format!("{} is not a gzip index", file.display()))?;
        Ok(parse_packages(&text, &base))
    })
    .await?
}

/// The packages dpkg says are installed.
pub fn installed() -> HashSet<String> {
    let text = std::fs::read_to_string("/var/lib/dpkg/status").unwrap_or_default();
    let mut out = HashSet::new();
    for para in text.split("\n\n") {
        let mut name = None;
        let mut ok = false;
        for line in para.lines() {
            if let Some(n) = line.strip_prefix("Package: ") {
                name = Some(n.trim().to_string());
            } else if let Some(s) = line.strip_prefix("Status: ") {
                ok = s.trim().ends_with(" installed");
            }
        }
        if let (Some(n), true) = (name, ok) {
            out.insert(n);
        }
    }
    out
}

/// The newest package named `name` among `pkgs`, by Debian version order.
pub fn newest<'a>(pkgs: &'a [Pkg], name: &str) -> Option<&'a Pkg> {
    pkgs.iter()
        .filter(|p| p.name == name)
        .max_by(|a, b| deb_cmp(&a.version, &b.version))
}

/// Debian version order (epoch, upstream, revision; `~` sorts first).
pub fn deb_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn split(v: &str) -> (u64, &str, &str) {
        let (epoch, rest) = match v.split_once(':') {
            Some((e, r)) => (e.parse().unwrap_or(0), r),
            None => (0, v),
        };
        let (up, rev) = rest.rsplit_once('-').unwrap_or((rest, "0"));
        (epoch, up, rev)
    }
    fn order(c: Option<char>) -> i64 {
        match c {
            None => 0,
            Some('~') => -1,
            Some(c) if c.is_ascii_alphabetic() => c as i64,
            Some(c) => c as i64 + 256,
        }
    }
    fn part(mut a: &str, mut b: &str) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        loop {
            if a.is_empty() && b.is_empty() {
                return Equal;
            }
            // Non-digit prefix.
            loop {
                let (ca, cb) = (a.chars().next(), b.chars().next());
                let da = ca.is_none_or(|c| c.is_ascii_digit());
                let db = cb.is_none_or(|c| c.is_ascii_digit());
                if da && db {
                    break;
                }
                let (oa, ob) = (
                    if da { 0 } else { order(ca) },
                    if db { 0 } else { order(cb) },
                );
                if oa != ob {
                    return oa.cmp(&ob);
                }
                a = &a[ca.map_or(0, char::len_utf8)..];
                b = &b[cb.map_or(0, char::len_utf8)..];
            }
            let na = a.find(|c: char| !c.is_ascii_digit()).unwrap_or(a.len());
            let nb = b.find(|c: char| !c.is_ascii_digit()).unwrap_or(b.len());
            let (xa, xb): (u64, u64) = (a[..na].parse().unwrap_or(0), b[..nb].parse().unwrap_or(0));
            if xa != xb {
                return xa.cmp(&xb);
            }
            a = &a[na..];
            b = &b[nb..];
        }
    }
    let (ea, ua, ra) = split(a);
    let (eb, ub, rb) = split(b);
    ea.cmp(&eb)
        .then_with(|| part(ua, ub))
        .then_with(|| part(ra, rb))
}

/// Downloads a package into `dir`, checked against the index.
pub async fn fetch(pkg: &Pkg, dir: &Path) -> anyhow::Result<PathBuf> {
    pm3_common::net::download_async(&pkg.url(), dir, Some(&pkg.sha256))
        .await
        .map_err(|e| anyhow!("{} {}: {e}", pkg.name, pkg.version))
}

/// Unpacks the files of a `.deb` into `dest`; `keep` says which (paths
/// relative to the root, like `usr/lib/postgresql/18/bin/postgres`).
/// Links that point to an absolute path are made relative to `dest`.
pub fn unpack(deb: &Path, dest: &Path, keep: &dyn Fn(&Path) -> bool) -> anyhow::Result<()> {
    let bytes = std::fs::read(deb)?;
    let (name, data) =
        data_member(&bytes).ok_or_else(|| anyhow!("{} is not a Debian package", deb.display()))?;
    let reader: Box<dyn Read> = if name.ends_with(".xz") {
        let mut out = Vec::new();
        lzma_rs::xz_decompress(&mut std::io::BufReader::new(data), &mut out)
            .map_err(|e| anyhow!("{}: {e:?}", deb.display()))?;
        Box::new(std::io::Cursor::new(out))
    } else if name.ends_with(".zst") {
        Box::new(zstd::stream::read::Decoder::new(data)?)
    } else if name.ends_with(".gz") {
        Box::new(flate2::read::GzDecoder::new(data))
    } else if name == "data.tar" {
        Box::new(data)
    } else {
        bail!("{}: unknown package data {name}", deb.display());
    };
    unpack_tree(reader, dest, keep)
}

/// The `data.tar*` member of an `ar` archive.
fn data_member(bytes: &[u8]) -> Option<(String, &[u8])> {
    let mut at = bytes.strip_prefix(b"!<arch>\n")?;
    while at.len() >= 60 {
        let head = &at[..60];
        let name = std::str::from_utf8(&head[..16])
            .ok()?
            .trim()
            .trim_end_matches('/');
        let size: usize = std::str::from_utf8(&head[48..58])
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let body = at.get(60..60 + size)?;
        if name.starts_with("data.tar") {
            return Some((name.to_string(), body));
        }
        let next = 60 + size + (size & 1);
        at = at.get(next..)?;
    }
    None
}

/// Unpacks a tar stream of a whole system tree (`./usr/...`) into `dest`.
pub fn unpack_tree(
    reader: impl Read,
    dest: &Path,
    keep: &dyn Fn(&Path) -> bool,
) -> anyhow::Result<()> {
    let mut archive = tar::Archive::new(reader);
    archive.set_preserve_permissions(true);
    archive.set_overwrite(true);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path: PathBuf = entry
            .path()?
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .collect();
        if path.as_os_str().is_empty() {
            continue;
        }
        if !pm3_common::archive::safe_entry(&path) {
            bail!(
                "the package has an entry outside its tree: {}",
                path.display()
            );
        }
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        if !keep(&path) {
            continue;
        }
        let target = dest.join(&path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if kind.is_symlink() {
            let Some(link) = entry.link_name()?.map(|l| l.into_owned()) else {
                continue;
            };
            #[cfg_attr(not(unix), allow(unused_variables))]
            let link = if link.is_absolute() {
                // `/usr/share/x` from `usr/lib/a/b`: `../../../usr/share/x`.
                let depth = path.components().count().saturating_sub(1);
                let mut rel = PathBuf::new();
                for _ in 0..depth {
                    rel.push("..");
                }
                rel.join(link.strip_prefix("/").unwrap_or(&link))
            } else {
                link
            };
            let _ = std::fs::remove_file(&target);
            #[cfg(unix)]
            std::os::unix::fs::symlink(&link, &target)?;
            continue;
        }
        if kind.is_hard_link() {
            if let Some(link) = entry.link_name()? {
                let from: PathBuf = link
                    .components()
                    .filter(|c| matches!(c, Component::Normal(_)))
                    .collect();
                let from = dest.join(from);
                if from.exists() {
                    let _ = std::fs::remove_file(&target);
                    std::fs::copy(&from, &target)?;
                }
            }
            continue;
        }
        if kind.is_file() {
            entry.unpack(&target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_indexes_read() {
        assert_eq!(upstream("1:18.7-1.pgdg13+5"), "18.7");
        assert_eq!(upstream("19~beta2-1.pgdg13+1"), "19beta2");
        assert!(deb_cmp("18.7-1.pgdg13+5", "18.7-1.pgdg13+2").is_gt());
        assert!(deb_cmp("19~beta2-1", "19-1").is_lt());
        assert!(deb_cmp("1:1.0", "2.0").is_gt());
        assert!(deb_cmp("18.10-1", "18.9-1").is_gt());
        let idx = parse_packages(
            "Package: postgresql-18\nVersion: 18.7-1\nDepends: libc6 (>= 2.38), locales | locales-all, libssl3t64:any\nFilename: pool/p.deb\nSize: 10\nSHA256: ab\nDescription: x\n more\n\nPackage: x\nVersion: 1\n",
            "https://r",
        );
        assert_eq!(idx.len(), 1);
        assert_eq!(
            idx[0].depends,
            vec![
                vec!["libc6".to_string()],
                vec!["locales".into(), "locales-all".into()],
                vec!["libssl3t64".into()]
            ]
        );
        assert_eq!(idx[0].url(), "https://r/pool/p.deb");
        let release = "Origin: x\nMD5Sum:\n 00 1 main/binary-amd64/Packages.gz\nSHA256:\n AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA 1 main/binary-amd64/Packages.gz\nSHA512:\n bb 1 main/binary-amd64/Packages.gz\n";
        assert_eq!(
            release_sum(release, "main/binary-amd64/Packages.gz").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    #[test]
    fn ar_members_are_found() {
        let mut ar = b"!<arch>\n".to_vec();
        for (name, body) in [("debian-binary", &b"2.0\n"[..]), ("data.tar", &b"xyz"[..])] {
            ar.extend(
                format!(
                    "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                    0,
                    0,
                    0,
                    644,
                    body.len()
                )
                .as_bytes(),
            );
            ar.extend(body);
            if body.len() % 2 == 1 {
                ar.push(b'\n');
            }
        }
        let (name, data) = data_member(&ar).unwrap();
        assert_eq!((name.as_str(), data), ("data.tar", &b"xyz"[..]));
    }
}

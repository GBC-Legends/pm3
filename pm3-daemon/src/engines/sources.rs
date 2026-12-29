//! Where engine builds come from: a fixed table of vendor hosts, written
//! here and nowhere else. A new release of an engine needs no change: its
//! versions are read from the vendor's own index, and checked against the
//! hashes the vendor publishes there, over HTTPS.
//!
//! | engine   | builds                               | versions from                 | checked with              |
//! |----------|--------------------------------------|-------------------------------|---------------------------|
//! | postgres | apt.postgresql.org (PGDG `.deb`)     | the PGDG `Packages` index     | SHA-256 in the index      |
//! | valkey   | download.valkey.io (tar.gz)          | GitHub releases of valkey-io  | the `.sha256` next to it  |
//! | mysql    | cdn.mysql.com (`linux-glibc` tar.xz) | dev.mysql.com download pages  | MD5 on the vendor's page, SHA-256 kept in the lock |
//! | mariadb  | archive.mariadb.org (bintar)         | downloads.mariadb.org REST    | `sha256sums.txt` next to it |
//! | sqlite   | the distribution's `sqlite3`         | the distribution's index      | SHA-256 in the index      |
//! | libraries an engine needs and the system lacks: the distribution's index           |
//!
//! Any other address is only what a project file names itself (`image`,
//! `build`, `extension from=`), with its `sha256`.

use super::debian::{self, Pkg, Repo};
use super::platform::Platform;
use anyhow::{anyhow, bail};
use pm3_common::database::{Engine, VersionReq, compare_versions, is_prerelease, major_of};
use std::path::Path;

pub const PGDG: &str = "https://apt.postgresql.org/pub/repos/apt";
pub const VALKEY_DOWNLOADS: &str = "https://download.valkey.io/releases";
pub const VALKEY_RELEASES: &str =
    "https://api.github.com/repos/valkey-io/valkey/releases?per_page=100";
pub const MYSQL_PAGES: &str = "https://dev.mysql.com/downloads/mysql";
pub const MYSQL_ARCHIVES: &str = "https://downloads.mysql.com/archives/community/";
pub const MYSQL_CDN: &str = "https://cdn.mysql.com";
pub const MARIADB_API: &str = "https://downloads.mariadb.org/rest-api/mariadb";
pub const MARIADB_ARCHIVE: &str = "https://archive.mariadb.org";

/// What to download for one build.
#[derive(Debug, Clone)]
pub enum Artifact {
    /// `.deb` packages (the engine's own; libraries are added at install).
    Debs(Vec<Pkg>),
    /// One archive (`.tar.gz`, `.tar.xz`), checked by the vendor's SHA-256,
    /// or by its MD5 where that is all it publishes (the SHA-256 of what
    /// was checked is then kept in the build's record).
    Tarball {
        url: String,
        sha256: Option<String>,
        md5: Option<String>,
    },
}

/// A version found in the vendor's index, and how to get it.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub engine: Engine,
    pub version: String,
    pub artifact: Artifact,
    /// `PGDG 18.7-1.pgdg13+5`, `download.valkey.io`.
    pub source: String,
    /// Extensions packaged with it (postgres): `vector`, `postgis`.
    pub variant: Vec<String>,
}

/// Picks the version `req` asks for among `versions` (vendor spelling).
pub fn pick(engine: Engine, req: &VersionReq, versions: &[String]) -> anyhow::Result<String> {
    let stable = |v: &&String| !is_prerelease(v);
    let newest = |it: Vec<&String>| {
        it.into_iter()
            .max_by(|a, b| compare_versions(a, b))
            .cloned()
    };
    let major = match req {
        VersionReq::Default => engine.default_major().unwrap_or("3").to_string(),
        VersionReq::Major(m) => m.clone(),
        VersionReq::Exact(v) | VersionReq::Pre(v) => {
            if versions.iter().any(|x| x == v) {
                return Ok(v.clone());
            }
            let m = major_of(engine, v);
            let mut near: Vec<&String> = versions
                .iter()
                .filter(|x| major_of(engine, x) == m)
                .collect();
            near.sort_by(|a, b| compare_versions(b, a));
            near.truncate(6);
            let near = if near.is_empty() {
                let mut all: Vec<&String> = versions.iter().filter(stable).collect();
                all.sort_by(|a, b| compare_versions(b, a));
                all.truncate(6);
                all
            } else {
                near
            };
            bail!(
                "there is no {engine} {v}; there are: {}",
                near.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    };
    let of_major: Vec<&String> = versions
        .iter()
        .filter(|v| major_of(engine, v) == major)
        .collect();
    if let Some(v) = newest(of_major.iter().copied().filter(stable).collect()) {
        return Ok(v);
    }
    if let Some(pre) = newest(of_major) {
        bail!(
            "{engine} {major} is not out yet; the latest pre-release is {pre}: write engine \"{engine} {pre}\" to take it"
        );
    }
    let mut majors: Vec<String> = versions
        .iter()
        .filter(stable)
        .map(|v| major_of(engine, v))
        .collect();
    majors.sort_by(|a, b| compare_versions(b, a));
    majors.dedup();
    majors.truncate(6);
    bail!(
        "there is no {engine} {major} for this system; there are: {}",
        majors.join(", ")
    )
}

fn pgdg_repos(p: &Platform, major: Option<&str>) -> anyhow::Result<Vec<Repo>> {
    if !p.debian_like() {
        bail!(
            "pm3 installs postgres from PGDG on Debian and Ubuntu; on {} give a build of your own: image \"/opt/postgres-18\"",
            p.os
        );
    }
    let code = p
        .codename
        .clone()
        .ok_or_else(|| anyhow!("/etc/os-release names no release (VERSION_CODENAME)"))?;
    let suite = format!("{code}-pgdg");
    let mut repos = vec![Repo::new(PGDG, &suite, "main")];
    if let Some(m) = major {
        repos.push(Repo::new(PGDG, &suite, m));
    }
    Ok(repos)
}

async fn pgdg_index(p: &Platform, major: Option<&str>, cache: &Path) -> anyhow::Result<Vec<Pkg>> {
    let mut all = Vec::new();
    for (i, repo) in pgdg_repos(p, major)?.iter().enumerate() {
        match debian::index(repo, p.deb_arch(), cache).await {
            Ok(pkgs) => all.extend(pkgs),
            // The per-major component is only for pre-releases.
            Err(_) if i > 0 => {}
            Err(e) => return Err(e),
        }
    }
    Ok(all)
}

/// A small index fetched at most every 6 hours (GitHub allows 60 requests
/// an hour without a token); an older copy serves when the host fails.
async fn cached_text(url: &str, name: &str, cache: &Path) -> anyhow::Result<String> {
    let file = cache.join(name);
    let age = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok());
    if age.is_some_and(|a| a < debian::INDEX_TTL)
        && let Ok(text) = std::fs::read_to_string(&file)
    {
        return Ok(text);
    }
    tokio::fs::create_dir_all(cache).await?;
    match pm3_common::net::fetch_text_async(url, cache).await {
        Ok(text) => {
            let _ = std::fs::write(&file, &text);
            Ok(text)
        }
        Err(e) => std::fs::read_to_string(&file).map_err(|_| anyhow!("{url}: {e}")),
    }
}

/// Finds the build `req` asks for.
pub async fn resolve(
    engine: Engine,
    req: &VersionReq,
    p: &Platform,
    cache: &Path,
    variant: &[String],
) -> anyhow::Result<Resolved> {
    if !variant.is_empty() && engine != Engine::Postgres {
        bail!("{engine} has no extension packages");
    }
    match engine {
        Engine::Postgres => {
            let wanted_major = match req {
                VersionReq::Default => engine.default_major().map(str::to_string),
                VersionReq::Major(m) => Some(m.clone()),
                VersionReq::Exact(v) | VersionReq::Pre(v) => Some(major_of(engine, v)),
            };
            let pkgs = pgdg_index(p, wanted_major.as_deref(), cache).await?;
            let versions: Vec<String> = pkgs
                .iter()
                .filter(|x| {
                    x.name.starts_with("postgresql-")
                        && x.name["postgresql-".len()..]
                            .bytes()
                            .all(|b| b.is_ascii_digit())
                })
                .map(Pkg::upstream)
                .collect();
            let version = pick(engine, req, &versions)?;
            let major = major_of(engine, &version);
            let pick_pkg = |name: &str| -> anyhow::Result<Pkg> {
                pkgs.iter()
                    .filter(|x| x.name == name && x.upstream() == version)
                    .max_by(|a, b| debian::deb_cmp(&a.version, &b.version))
                    .cloned()
                    .ok_or_else(|| anyhow!("PGDG has no {name} {version}"))
            };
            let server = pick_pkg(&format!("postgresql-{major}"))?;
            let client = pkgs
                .iter()
                .find(|x| {
                    x.name == format!("postgresql-client-{major}") && x.version == server.version
                })
                .cloned()
                .map_or_else(|| pick_pkg(&format!("postgresql-client-{major}")), Ok)?;
            let libpq = debian::newest(&pkgs, "libpq5")
                .cloned()
                .ok_or_else(|| anyhow!("PGDG has no libpq5"))?;
            let mut debs = vec![server, client, libpq];
            let mut source = format!("PGDG {}", debs[0].version);
            let mut queue = Vec::new();
            for ext in variant {
                let (Some(name), _, _) = extension_package(ext, &major) else {
                    continue;
                };
                let pkg = debian::newest(&pkgs, &name).cloned().ok_or_else(|| {
                    anyhow!(
                        "PGDG has no package {name} for extension {ext} of postgres {major}; give it yourself: extension \"{ext}\" from=\"URL or directory\" sha256=\"…\""
                    )
                })?;
                source.push_str(&format!(" + {} {}", pkg.name, pkg.version));
                queue.push(pkg.clone());
                debs.push(pkg);
            }
            // What the extensions need from PGDG itself (`-scripts`, libraries
            // newer than the distribution's); the rest comes from the
            // distribution at install.
            let installed = debian::installed();
            let skip = [
                "postgresql-common".to_string(),
                "postgresql-client-common".into(),
                format!("postgresql-{major}"),
                format!("postgresql-client-{major}"),
            ];
            while let Some(pkg) = queue.pop() {
                for alts in &pkg.depends {
                    let name = &alts[0];
                    if skip.contains(name)
                        || installed.contains(name)
                        || debs.iter().any(|d| &d.name == name)
                    {
                        continue;
                    }
                    if let Some(dep) = debian::newest(&pkgs, name) {
                        queue.push(dep.clone());
                        debs.push(dep.clone());
                    }
                }
                if debs.len() > 80 {
                    bail!("the extensions need more than 80 packages from PGDG");
                }
            }
            Ok(Resolved {
                variant: variant.to_vec(),
                engine,
                source,
                version,
                artifact: Artifact::Debs(debs),
            })
        }
        Engine::Valkey => {
            let text = cached_text(VALKEY_RELEASES, "valkey-releases.json", cache).await?;
            let json: serde_json::Value = serde_json::from_str(&text)?;
            let versions: Vec<String> = json
                .as_array()
                .ok_or_else(|| anyhow!("{VALKEY_RELEASES}: not a list of releases"))?
                .iter()
                .filter_map(|r| r["tag_name"].as_str())
                .map(|t| t.trim_start_matches('v').to_string())
                .collect();
            let version = pick(engine, req, &versions)?;
            let build = match p.glibc() {
                Some(v) if v >= (2, 39) => "noble",
                Some(v) if v >= (2, 35) => "jammy",
                Some((a, b)) => bail!(
                    "valkey's builds need glibc 2.35 or later; this system has {a}.{b}: give a build of your own with image"
                ),
                None => bail!(
                    "valkey's builds are for glibc; this system has another C library: give a build of your own with image"
                ),
            };
            let arch = match p.arch {
                "aarch64" => "arm64",
                _ => "x86_64",
            };
            let name = format!("valkey-{version}-{build}-{arch}.tar.gz");
            let url = format!("{VALKEY_DOWNLOADS}/{name}");
            let sums = pm3_common::net::fetch_text_async(&format!("{url}.sha256"), cache)
                .await
                .map_err(|e| anyhow!("{url}.sha256: {e}"))?;
            let sha256 = pm3_common::net::sum_for(&sums, &name)
                .or_else(|| sums.split_whitespace().next())
                .filter(|s| pm3_common::database::valid_sha256(s))
                .ok_or_else(|| anyhow!("{url}.sha256 holds no hash"))?
                .to_ascii_lowercase();
            Ok(Resolved {
                variant: Vec::new(),
                engine,
                version,
                artifact: Artifact::Tarball {
                    url,
                    sha256: Some(sha256),
                    md5: None,
                },
                source: "download.valkey.io".into(),
            })
        }
        Engine::Sqlite => {
            if !p.debian_like() {
                bail!(
                    "pm3 takes sqlite3 from the packages of Debian and Ubuntu; on {} put sqlite3 in PATH",
                    p.os
                );
            }
            let mut pkgs = Vec::new();
            for repo in p.distro_repos() {
                if let Ok(found) = debian::index(&repo, p.deb_arch(), cache).await {
                    pkgs.extend(found);
                }
            }
            let tool = debian::newest(&pkgs, "sqlite3")
                .cloned()
                .ok_or_else(|| anyhow!("the distribution's index has no sqlite3"))?;
            let version = tool.upstream();
            if let VersionReq::Exact(v) | VersionReq::Pre(v) = req
                && *v != version
            {
                bail!(
                    "this system's packages have sqlite {version}, not {v}: write engine \"sqlite\""
                );
            }
            let mut debs = vec![tool];
            if let Some(lib) = debian::newest(&pkgs, "libsqlite3-0") {
                debs.push(lib.clone());
            }
            Ok(Resolved {
                variant: Vec::new(),
                engine,
                version,
                artifact: Artifact::Debs(debs),
                source: "distribution packages".into(),
            })
        }
        Engine::Mysql => mysql(req, p, cache).await,
        Engine::Mariadb => mariadb(req, p, cache).await,
        Engine::Mongodb => bail!(
            "this pm3 does not download {engine} yet; give a build of your own: image \"/opt/{engine}\""
        ),
    }
}

/// The `linux-glibc` archives on one MySQL download page: `(file, md5)`.
pub fn mysql_files(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("(mysql-") {
        rest = &rest[i + 1..];
        let Some(end) = rest.find(')') else { break };
        let file = rest[..end].to_string();
        rest = &rest[end..];
        // The server, not its test suite or router (`mysql-test-…`).
        let server = file
            .strip_prefix("mysql-")
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
        if !server || !file.ends_with(".tar.xz") || !file.contains("-linux-glibc") {
            continue;
        }
        let Some(m) = rest.find("class=\"md5\">") else {
            break;
        };
        let after = &rest[m + "class=\"md5\">".len()..];
        let md5: String = after.chars().take_while(char::is_ascii_hexdigit).collect();
        if md5.len() == 32 && !out.iter().any(|(f, _)| *f == file) {
            out.push((file, md5.to_ascii_lowercase()));
        }
    }
    out
}

/// `mysql-8.4.6-linux-glibc2.28-x86_64-minimal.tar.xz` → `8.4.6`.
fn mysql_version_of(file: &str) -> Option<&str> {
    let rest = file.strip_prefix("mysql-")?;
    Some(&rest[..rest.find("-linux-")?])
}

/// The archive of version `v` for this system: the smallest one (minimal),
/// built for a C library this one runs.
fn mysql_pick_file(
    files: &[(String, String)],
    v: &str,
    arch: &str,
    have: (u32, u32),
) -> anyhow::Result<(String, String)> {
    let arch = match arch {
        "aarch64" => "aarch64",
        _ => "x86_64",
    };
    // (glibc, minimal, file)
    type Best<'a> = ((u32, u32), bool, &'a (String, String));
    let mut best: Option<Best> = None;
    for f in files {
        if mysql_version_of(&f.0) != Some(v) {
            continue;
        }
        let Some(rest) = f.0.split("-linux-glibc").nth(1) else {
            continue;
        };
        let (glibc, tail) = rest.split_once('-').unwrap_or((rest, ""));
        let Some((a, b)) = glibc.split_once('.') else {
            continue;
        };
        let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) else {
            continue;
        };
        let minimal = tail == format!("{arch}-minimal.tar.xz");
        if !(minimal || tail == format!("{arch}.tar.xz")) || (a, b) > have {
            continue;
        }
        let better = match &best {
            None => true,
            Some((g, m, _)) => (minimal, (a, b)) > (*m, *g),
        };
        if better {
            best = Some(((a, b), minimal, f));
        }
    }
    best.map(|(_, _, f)| f.clone()).ok_or_else(|| {
        anyhow!(
            "MySQL publishes no {arch} build of {v} for glibc {}.{}: give a build of your own with image",
            have.0,
            have.1
        )
    })
}

/// MySQL: the newest version of a series from its download page, an older
/// one from the vendor's archive; the MD5 is the one published beside it.
async fn mysql(req: &VersionReq, p: &Platform, cache: &Path) -> anyhow::Result<Resolved> {
    let engine = Engine::Mysql;
    let major = match req {
        VersionReq::Default => engine.default_major().unwrap_or("8.4").to_string(),
        VersionReq::Major(m) => m.clone(),
        VersionReq::Exact(v) | VersionReq::Pre(v) => major_of(engine, v),
    };
    // 8.0 and 8.4 have pages of their own; the newest innovation series is
    // on the main page.
    let page = if major == "8.0" || major == "8.4" {
        format!("{MYSQL_PAGES}/{major}.html?os=2")
    } else {
        format!("{MYSQL_PAGES}/?os=2")
    };
    let (current, page_err) = match cached_page(&page, &format!("mysql-{major}.html"), cache).await
    {
        Ok(html) => (mysql_files(&html), None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let newest = current
        .iter()
        .filter_map(|(f, _)| mysql_version_of(f))
        .find(|v| major_of(engine, v) == major)
        .map(str::to_string);
    let version = match (req, &newest) {
        (VersionReq::Exact(v) | VersionReq::Pre(v), _) => v.clone(),
        (_, Some(v)) => v.clone(),
        (_, None) => {
            let list = cached_page(MYSQL_ARCHIVES, "mysql-archives.html", cache)
                .await
                .unwrap_or_default();
            let versions = option_values(&list);
            if versions.is_empty()
                && let Some(e) = page_err
            {
                return Err(e);
            }
            pick(engine, req, &versions)?
        }
    };
    let (files, base) = if newest.as_deref() == Some(version.as_str()) {
        (current, format!("{MYSQL_CDN}/Downloads/MySQL-{major}"))
    } else {
        let html = cached_page(
            &format!("{MYSQL_ARCHIVES}?tpl=platform&os=2&version={version}"),
            &format!("mysql-archive-{version}.html"),
            cache,
        )
        .await?;
        let files = mysql_files(&html);
        if files.is_empty() {
            let list = cached_page(MYSQL_ARCHIVES, "mysql-archives.html", cache)
                .await
                .unwrap_or_default();
            let mut versions = option_values(&list);
            if let Some(v) = &newest {
                versions.push(v.clone());
            }
            pick(engine, &VersionReq::Exact(version.clone()), &versions)?;
            bail!("MySQL's archive lists no Linux builds of {version}");
        }
        (files, format!("{MYSQL_CDN}/archives/mysql-{major}"))
    };
    let have = p.glibc().ok_or_else(|| {
        anyhow!(
            "MySQL's builds are for glibc; this system has another C library: give a build of your own with image"
        )
    })?;
    let (file, md5) = mysql_pick_file(&files, &version, p.arch, have)?;
    Ok(Resolved {
        engine,
        source: format!("cdn.mysql.com {file}"),
        version,
        artifact: Artifact::Tarball {
            url: format!("{base}/{file}"),
            sha256: None,
            md5: Some(md5),
        },
        variant: Vec::new(),
    })
}

/// `<option value="8.4.6">` values of a page.
fn option_values(html: &str) -> Vec<String> {
    html.split("<option value=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .map(str::to_string)
        .collect()
}

/// A page cached like an index; an address without a file name is fine.
async fn cached_page(url: &str, name: &str, cache: &Path) -> anyhow::Result<String> {
    let file = cache.join(name);
    let age = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok());
    if age.is_some_and(|a| a < debian::INDEX_TTL)
        && let Ok(text) = std::fs::read_to_string(&file)
    {
        return Ok(text);
    }
    tokio::fs::create_dir_all(cache).await?;
    match pm3_common::net::fetch_page_async(url, cache).await {
        Ok(text) => {
            let _ = std::fs::write(&file, &text);
            Ok(text)
        }
        Err(e) => std::fs::read_to_string(&file).map_err(|_| anyhow!("{url}: {e}")),
    }
}

/// MariaDB: series and their status from MariaDB's REST API (only a
/// `Stable` series is taken without its full number), the build from
/// archive.mariadb.org, checked against `sha256sums.txt` beside it.
async fn mariadb(req: &VersionReq, p: &Platform, cache: &Path) -> anyhow::Result<Resolved> {
    let engine = Engine::Mariadb;
    if p.arch != "x86_64" {
        bail!(
            "MariaDB publishes Linux builds for x86_64 only; on {} give a build of your own: image \"/opt/mariadb\"",
            p.arch
        );
    }
    if p.glibc().is_none() {
        bail!(
            "MariaDB's builds are for glibc; this system has another C library: give a build of your own with image"
        );
    }
    let text = cached_page(&format!("{MARIADB_API}/"), "mariadb-series.json", cache).await?;
    let json: serde_json::Value = serde_json::from_str(&text)?;
    let series: Vec<(String, String)> = json["major_releases"]
        .as_array()
        .ok_or_else(|| anyhow!("{MARIADB_API}/: no list of series"))?
        .iter()
        .filter_map(|r| {
            Some((
                r["release_id"].as_str()?.to_string(),
                r["release_status"].as_str().unwrap_or("").to_string(),
            ))
        })
        .collect();
    let major = match req {
        VersionReq::Default => engine.default_major().unwrap_or("11.8").to_string(),
        VersionReq::Major(m) => m.clone(),
        VersionReq::Exact(v) | VersionReq::Pre(v) => major_of(engine, v),
    };
    let status = series
        .iter()
        .find(|(id, _)| *id == major)
        .map(|(_, s)| s.clone())
        .ok_or_else(|| {
            anyhow!(
                "there is no mariadb {major}; there are: {}",
                series
                    .iter()
                    .filter(|(_, s)| s == "Stable")
                    .map(|(id, _)| id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
    let text = cached_page(
        &format!("{MARIADB_API}/{major}/"),
        &format!("mariadb-{major}.json"),
        cache,
    )
    .await?;
    let json: serde_json::Value = serde_json::from_str(&text)?;
    let versions: Vec<String> = json["releases"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let version = match req {
        VersionReq::Exact(_) | VersionReq::Pre(_) => pick(engine, req, &versions)?,
        _ if status != "Stable" => bail!(
            "mariadb {major} is not stable yet ({status}); write its full version to take it: engine \"mariadb {}\"",
            versions
                .iter()
                .max_by(|a, b| compare_versions(a, b))
                .cloned()
                .unwrap_or_else(|| format!("{major}.0"))
        ),
        _ => pick(engine, &VersionReq::Major(major.clone()), &versions)?,
    };
    let dir = format!("{MARIADB_ARCHIVE}/mariadb-{version}/bintar-linux-systemd-x86_64");
    let file = format!("mariadb-{version}-linux-systemd-x86_64.tar.gz");
    let sums = pm3_common::net::fetch_text_async(&format!("{dir}/sha256sums.txt"), cache)
        .await
        .map_err(|e| anyhow!("{dir}/sha256sums.txt: {e}"))?;
    let sha256 = pm3_common::net::sum_for(&sums, &file)
        .ok_or_else(|| anyhow!("{dir}/sha256sums.txt has no sum for {file}"))?
        .to_ascii_lowercase();
    Ok(Resolved {
        engine,
        version,
        source: "archive.mariadb.org".into(),
        artifact: Artifact::Tarball {
            url: format!("{dir}/{file}"),
            sha256: Some(sha256),
            md5: None,
        },
        variant: Vec::new(),
    })
}

/// The package of a postgres extension for major `major`, and the name
/// `CREATE EXTENSION` takes.
pub fn extension_package(name: &str, major: &str) -> (Option<String>, String, bool) {
    // (package, extension, needs shared_preload_libraries)
    const BUILTIN: &[&str] = &[
        "pg_stat_statements",
        "pgcrypto",
        "uuid-ossp",
        "citext",
        "hstore",
        "pg_trgm",
        "btree_gin",
        "btree_gist",
        "fuzzystrmatch",
        "intarray",
        "ltree",
        "tablefunc",
        "unaccent",
        "postgres_fdw",
        "dblink",
        "pg_buffercache",
        "pgstattuple",
        "pg_prewarm",
        "earthdistance",
        "cube",
        "isn",
        "seg",
        "tsm_system_rows",
        "amcheck",
        "bloom",
        "plpgsql",
    ];
    if BUILTIN.contains(&name) {
        let preload = name == "pg_stat_statements";
        return (None, name.to_string(), preload);
    }
    match name {
        "pgvector" | "vector" => (
            Some(format!("postgresql-{major}-pgvector")),
            "vector".into(),
            false,
        ),
        "postgis" => (
            Some(format!("postgresql-{major}-postgis-3")),
            "postgis".into(),
            false,
        ),
        "pg_cron" => (
            Some(format!("postgresql-{major}-cron")),
            "pg_cron".into(),
            true,
        ),
        "timescaledb" => (
            Some(format!("postgresql-{major}-timescaledb")),
            "timescaledb".into(),
            true,
        ),
        other => (
            Some(format!("postgresql-{major}-{}", other.replace('_', "-"))),
            other.to_string(),
            false,
        ),
    }
}

/// Packages of the distribution a soname may come from: `libssl.so.3` →
/// `libssl3`, `libssl3t64`.
pub fn packages_for_soname(soname: &str) -> Vec<String> {
    let Some((stem, ver)) = soname.split_once(".so.") else {
        return Vec::new();
    };
    let ver = ver.split('.').next().unwrap_or("");
    if stem == "libz" {
        return vec!["zlib1g".into()];
    }
    let sep = if stem.ends_with(|c: char| c.is_ascii_digit()) {
        "-"
    } else {
        ""
    };
    let base = format!("{stem}{sep}{ver}");
    vec![base.clone(), format!("{base}t64")]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_picked_like_the_plan_says() {
        let v: Vec<String> = ["17.9", "18.6", "18.7", "19beta1", "19beta2"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let e = Engine::Postgres;
        assert_eq!(pick(e, &VersionReq::Default, &v).unwrap(), "18.7");
        assert_eq!(
            pick(e, &VersionReq::Major("17".into()), &v).unwrap(),
            "17.9"
        );
        assert_eq!(
            pick(e, &VersionReq::Exact("18.6".into()), &v).unwrap(),
            "18.6"
        );
        assert_eq!(
            pick(e, &VersionReq::Pre("19beta2".into()), &v).unwrap(),
            "19beta2"
        );
        let err = pick(e, &VersionReq::Major("19".into()), &v)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("not out yet") && err.contains("19beta2"),
            "{err}"
        );
        let err = pick(e, &VersionReq::Pre("19.0.1-rc42342".into()), &v)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("there is no postgres 19.0.1-rc42342") && err.contains("19beta2"),
            "{err}"
        );
        let err = pick(e, &VersionReq::Major("12".into()), &v)
            .unwrap_err()
            .to_string();
        assert!(err.contains("18, 17"), "{err}");
        assert_eq!(
            packages_for_soname("libssl.so.3"),
            ["libssl3", "libssl3t64"]
        );
        assert_eq!(
            packages_for_soname("liblz4.so.1"),
            ["liblz4-1", "liblz4-1t64"]
        );
        assert_eq!(packages_for_soname("libz.so.1"), ["zlib1g"]);
        assert_eq!(extension_package("pgvector", "18").1, "vector");
    }

    #[test]
    fn mysql_pages_are_read() {
        let html = r#"
            <td class="sub-text">(mysql-8.4.13.1-linux-glibc2.28-aarch64.tar.xz)</td>
            MD5: <code class="md5">33b980aeda4fd6a708d0c286b3846aed</code> |
            <td class="sub-text">(mysql-8.4.13.1-linux-glibc2.28-x86_64-minimal.tar.xz)</td>
            MD5: <code class="md5">3CDDBB125559AF4E109C3203CC9E549C</code> |
            <td class="sub-text">(mysql-8.4.13.1-linux-glibc2.28-x86_64.tar.xz)</td>
            MD5: <code class="md5">664debedae0ec2ac0ffd327ab972bf16</code> |
            <td class="sub-text">(mysql-test-8.4.13.1-linux-glibc2.28-x86_64-minimal.tar.xz)</td>
            MD5: <code class="md5">53dd0be19abb06596598021e624e7fb9</code> |
            <option value="8.4.6"><option value="8.4.5"><option value="">"#;
        let files = mysql_files(html);
        assert_eq!(files.len(), 3, "{files:?}");
        let (f, md5) = mysql_pick_file(&files, "8.4.13.1", "x86_64", (2, 41)).unwrap();
        assert_eq!(f, "mysql-8.4.13.1-linux-glibc2.28-x86_64-minimal.tar.xz");
        assert_eq!(md5, "3cddbb125559af4e109c3203cc9e549c");
        let (f, _) = mysql_pick_file(&files, "8.4.13.1", "aarch64", (2, 36)).unwrap();
        assert!(f.ends_with("aarch64.tar.xz"));
        assert!(mysql_pick_file(&files, "8.4.13.1", "x86_64", (2, 17)).is_err());
        assert_eq!(option_values(html), ["8.4.6", "8.4.5"]);
    }
}

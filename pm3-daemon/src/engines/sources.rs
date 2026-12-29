//! Where engine builds come from: a fixed table of vendor hosts, written
//! here and nowhere else. A new release of an engine needs no change: its
//! versions are read from the vendor's own index, and checked against the
//! hashes the vendor publishes there, over HTTPS.
//!
//! | engine   | builds                               | versions from                 | checked with              |
//! |----------|--------------------------------------|-------------------------------|---------------------------|
//! | postgres | apt.postgresql.org (PGDG `.deb`)     | the PGDG `Packages` index     | SHA-256 in the index      |
//! | valkey   | download.valkey.io (tar.gz)          | GitHub releases of valkey-io  | the `.sha256` next to it  |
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

/// What to download for one build.
#[derive(Debug, Clone)]
pub enum Artifact {
    /// `.deb` packages (the engine's own; libraries are added at install).
    Debs(Vec<Pkg>),
    /// One archive.
    Tarball { url: String, sha256: String },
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
                artifact: Artifact::Tarball { url, sha256 },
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
        Engine::Mysql | Engine::Mariadb | Engine::Mongodb => bail!(
            "this pm3 does not download {engine} yet; give a build of your own: image \"/opt/{engine}\""
        ),
    }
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
}

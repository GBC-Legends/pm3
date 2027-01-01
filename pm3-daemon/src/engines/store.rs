//! The store of engine builds: one copy of each build per machine, shared by
//! every daemon (`/var/lib/pm3/engines`, written only by root), and each
//! daemon's own (`~/.pm3/engines`) for what the shared one lacks.
//!
//! A build is `<root>/<engine>/<version>-<platform>/` with `build.json`.
//! It is unpacked next to its final place and renamed into it, so a build
//! that is there is whole. Each daemon keeps the hashes of the builds it
//! uses in its own lock ([`super::lock`]) and checks them before each start.

use super::debian::{self, Pkg};
use super::lock::{self, Lock};
use super::platform::Platform;
use super::sources::{self, Artifact, Resolved};
use anyhow::{Context, anyhow, bail};
use pm3_common::database::{Engine, VersionReq, compare_versions, major_of};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const SHARED: &str = "/var/lib/pm3/engines";

/// One installed build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub engine: Engine,
    pub version: String,
    /// `postgres/18.7-debian13-amd64`: its name in the store and the lock.
    pub name: String,
    pub dir: PathBuf,
    pub bin: PathBuf,
    /// Directories for `LD_LIBRARY_PATH`.
    pub lib_path: Vec<PathBuf>,
    pub source: String,
    /// Extensions packaged with it (postgres).
    pub variant: Vec<String>,
}

impl Build {
    pub fn tool(&self, name: &str) -> PathBuf {
        self.bin.join(name)
    }

    /// `LD_LIBRARY_PATH` for its programs.
    pub fn ld_path(&self) -> String {
        self.lib_path
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    engine: Engine,
    version: String,
    platform: String,
    /// Relative to the build.
    bin: String,
    lib: Vec<String>,
    source: String,
    /// `name version sha256` of each package or archive.
    downloads: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    variant: Vec<String>,
}

pub struct Store {
    pub shared: PathBuf,
    pub own: PathBuf,
    /// This daemon runs as root: it writes the shared store.
    pub root: bool,
    pub cache: PathBuf,
    pub lock: Lock,
}

static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Held while builds are installed or removed: one change of the store at a time.
pub async fn installing() -> tokio::sync::MutexGuard<'static, ()> {
    INSTALLING.lock().await
}

impl Store {
    pub fn new(home: &Path) -> Self {
        #[cfg(unix)]
        let root = unsafe { libc::geteuid() } == 0;
        #[cfg(not(unix))]
        let root = false;
        let shared = PathBuf::from(SHARED);
        let write = if root {
            shared.clone()
        } else {
            home.join("engines")
        };
        Store {
            cache: write.join("index-cache"),
            shared,
            own: home.join("engines"),
            root,
            lock: Lock::new(home),
        }
    }

    pub fn write_root(&self) -> &Path {
        if self.root { &self.shared } else { &self.own }
    }

    fn roots(&self) -> Vec<&Path> {
        if self.root {
            vec![&self.shared]
        } else {
            vec![&self.shared, &self.own]
        }
    }

    /// Every build of `engine` in the store, for this platform.
    pub fn installed(&self, engine: Engine, p: &Platform) -> Vec<Build> {
        let tag = p.tag();
        let mut out = Vec::new();
        for root in self.roots() {
            let Ok(dirs) = std::fs::read_dir(root.join(engine.as_str())) else {
                continue;
            };
            for d in dirs.flatten() {
                let dir = d.path();
                let Ok(text) = std::fs::read_to_string(dir.join("build.json")) else {
                    continue;
                };
                let Ok(m) = serde_json::from_str::<Manifest>(&text) else {
                    continue;
                };
                if m.platform != tag || m.engine != engine {
                    continue;
                }
                let name = format!(
                    "{}/{}",
                    engine,
                    dir.file_name().unwrap_or_default().to_string_lossy()
                );
                if out.iter().any(|b: &Build| b.name == name) {
                    continue;
                }
                out.push(Build {
                    engine,
                    version: m.version,
                    name,
                    bin: dir.join(&m.bin),
                    lib_path: m.lib.iter().map(|l| dir.join(l)).collect(),
                    dir,
                    source: m.source,
                    variant: m.variant,
                });
            }
        }
        out.sort_by(|a, b| compare_versions(&b.version, &a.version));
        out
    }

    /// The installed build `req` takes without asking the network: the one
    /// in use (`current`) if it still fits, or an exact version.
    pub fn find(
        &self,
        engine: Engine,
        req: &VersionReq,
        current: Option<&str>,
        p: &Platform,
        variant: &[String],
    ) -> Option<Build> {
        let all: Vec<Build> = self
            .installed(engine, p)
            .into_iter()
            .filter(|b| b.variant == variant)
            .collect();
        let fits = |v: &str| match req {
            VersionReq::Default => true,
            VersionReq::Major(m) => major_of(engine, v) == *m,
            VersionReq::Exact(x) | VersionReq::Pre(x) => v == x,
        };
        if let Some(cur) = current
            && fits(cur)
            && let Some(b) = all.iter().find(|b| b.version == cur)
        {
            return Some(b.clone());
        }
        match req {
            VersionReq::Exact(x) | VersionReq::Pre(x) => all.into_iter().find(|b| b.version == *x),
            _ => None,
        }
    }

    /// Every build of this platform, of every engine.
    pub fn all_installed(&self, p: &Platform) -> Vec<Build> {
        pm3_common::database::ENGINES
            .iter()
            .flat_map(|e| self.installed(*e, p))
            .collect()
    }

    /// Whether this daemon may remove or replace the build.
    pub fn writes(&self, b: &Build) -> bool {
        b.dir.starts_with(self.write_root())
    }

    /// Takes a build out of the store: renamed away first, so no one starts
    /// half of it.
    pub fn remove(&self, b: &Build) -> anyhow::Result<()> {
        if !self.writes(b) {
            bail!(
                "{} is in the shared store; only the root daemon removes it",
                b.name
            );
        }
        let tmp = self.write_root().join(".tmp");
        std::fs::create_dir_all(&tmp)?;
        let away = tmp.join(format!("gone-{}", b.name.replace('/', "-")));
        let _ = std::fs::remove_dir_all(&away);
        std::fs::rename(&b.dir, &away)?;
        std::fs::remove_dir_all(&away)?;
        self.lock.forget(&b.name)
    }

    /// Installs the same version again from its source (the caller holds
    /// [`installing`]).
    pub async fn reinstall(&self, b: &Build, p: &Platform) -> anyhow::Result<Build> {
        let req = VersionReq::Exact(b.version.clone());
        let resolved = sources::resolve(b.engine, &req, p, &self.cache, &b.variant).await?;
        self.remove(b)?;
        self.install(resolved, p).await
    }

    /// Removes what an interrupted install left.
    pub fn clean_tmp(&self) {
        let _ = std::fs::remove_dir_all(self.write_root().join(".tmp"));
    }

    /// Checks a build against this daemon's lock; a build it has not used
    /// yet is recorded as it is (it was checked when it was installed).
    pub fn verify(&self, b: &Build) -> anyhow::Result<()> {
        if !self.lock.knows(&b.name) {
            return self.lock.record(&b.name, &lock::scan(&b.dir)?);
        }
        let changed = self.lock.check(&b.name, &b.dir)?;
        if changed.is_empty() {
            return Ok(());
        }
        let mut shown: Vec<&str> = changed.iter().map(String::as_str).take(5).collect();
        if changed.len() > 5 {
            shown.push("…");
        }
        bail!(
            "engine {} {} was changed since it was installed: {}; it is not started (reinstall it: pm3 engines repair, or accept the change: pm3 db trust NAME)",
            b.engine,
            b.version,
            shown.join(", ")
        )
    }

    /// Records the build as it is now; returns the files that had changed.
    pub fn trust(&self, b: &Build) -> anyhow::Result<Vec<String>> {
        let changed = if self.lock.knows(&b.name) {
            self.lock.check(&b.name, &b.dir)?
        } else {
            Vec::new()
        };
        self.lock.record(&b.name, &lock::scan(&b.dir)?)?;
        Ok(changed)
    }

    /// The build for `req`: installed, or found in the vendor's index and
    /// installed now.
    pub async fn ensure(
        &self,
        engine: Engine,
        req: &VersionReq,
        current: Option<&str>,
        p: &Platform,
        variant: &[String],
    ) -> anyhow::Result<Build> {
        if let Some(b) = self.find(engine, req, current, p, variant) {
            return Ok(b);
        }
        let _one = INSTALLING.lock().await;
        // The version in use stays: another set of extensions is no update.
        let pinned;
        let req = match current {
            Some(cur) if fits(engine, req, cur) => {
                pinned = VersionReq::Exact(cur.to_string());
                &pinned
            }
            _ => req,
        };
        let resolved = sources::resolve(engine, req, p, &self.cache, variant).await?;
        if let Some(b) = self
            .installed(engine, p)
            .into_iter()
            .find(|b| b.version == resolved.version && b.variant == variant)
        {
            return Ok(b);
        }
        self.install(resolved, p).await
    }

    pub async fn install(&self, r: Resolved, p: &Platform) -> anyhow::Result<Build> {
        let root = self.write_root().to_path_buf();
        if crate::disk::low() {
            anyhow::bail!(
                "the disk is too full to install {} {}: free some space first",
                r.engine,
                r.version
            );
        }
        // A build unpacks to a few hundred MB, with its download beside it;
        // MongoDB's three archives to more than a GB before they are pruned.
        let room = if r.engine == Engine::Mongodb {
            2 << 30
        } else {
            1 << 30
        };
        crate::disk::ensure_room(&root, room, &format!("{} {}", r.engine, r.version))?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp = root
            .join(".tmp")
            .join(format!("{}-{}-{nanos}", r.engine, r.version));
        let result = self.install_in(&r, p, &root, &tmp).await;
        if std::env::var_os("PM3_KEEP_ENGINE_TMP").is_none() {
            let _ = tokio::fs::remove_dir_all(&tmp).await;
        }
        result
    }

    async fn install_in(
        &self,
        r: &Resolved,
        p: &Platform,
        root: &Path,
        tmp: &Path,
    ) -> anyhow::Result<Build> {
        let dl = tmp.join("dl");
        let tree = tmp.join("tree");
        tokio::fs::create_dir_all(&dl).await?;
        tokio::fs::create_dir_all(&tree).await?;
        let triplet = p.triplet();
        let major = major_of(r.engine, &r.version);
        let mut downloads = Vec::new();
        let (bin, lib): (String, Vec<String>) = match r.engine {
            Engine::Postgres => (
                format!("usr/lib/postgresql/{major}/bin"),
                vec![
                    format!("usr/lib/{triplet}"),
                    format!("lib/{triplet}"),
                    "usr/lib".into(),
                ],
            ),
            Engine::Sqlite => (
                "usr/bin".into(),
                vec![
                    format!("usr/lib/{triplet}"),
                    format!("lib/{triplet}"),
                    "usr/lib".into(),
                ],
            ),
            // Libraries the system lacks come from its packages, into usr/lib.
            _ => (
                "bin".into(),
                vec![
                    "lib".into(),
                    format!("usr/lib/{triplet}"),
                    format!("lib/{triplet}"),
                ],
            ),
        };
        match &r.artifact {
            Artifact::Debs(pkgs) => {
                for pkg in pkgs {
                    let file = debian::fetch(pkg, &dl).await?;
                    downloads.push(format!("{} {} {}", pkg.name, pkg.version, pkg.sha256));
                    let keep = keeper(r.engine, &major, triplet);
                    let tree2 = tree.clone();
                    tokio::task::spawn_blocking(move || debian::unpack(&file, &tree2, &*keep))
                        .await??;
                }
                if p.debian_like() {
                    let more = self.add_libraries(pkgs, p, &dl, &tree).await?;
                    downloads.extend(more);
                }
            }
            Artifact::Tarball { url, sha256, md5 } => {
                let (from, line) = fetch_archive(
                    url,
                    sha256.as_deref(),
                    md5.as_deref(),
                    &dl,
                    &tmp.join("x"),
                    &r.version,
                )
                .await?;
                downloads.push(line);
                tokio::fs::remove_dir_all(&tree).await?;
                tokio::fs::rename(&from, &tree).await?;
                prune(r.engine, &tree)?;
            }
            Artifact::Bundle(parts) => {
                for (i, (url, sha256)) in parts.iter().enumerate() {
                    let (from, line) = fetch_archive(
                        url,
                        Some(sha256),
                        None,
                        &dl,
                        &tmp.join(format!("x{i}")),
                        &r.version,
                    )
                    .await?;
                    downloads.push(line);
                    if i == 0 {
                        tokio::fs::remove_dir_all(&tree).await?;
                        tokio::fs::rename(&from, &tree).await?;
                    } else {
                        add_part(&from, &tree)?;
                    }
                }
                prune(r.engine, &tree)?;
            }
        }
        // ldconfig makes the soname links on a system; here pm3 does.
        for l in &lib {
            soname_links(&tree.join(l))?;
        }
        // Libraries the system lacks, by what the dynamic linker says: of
        // the programs, and of the extensions packaged with them.
        let mut checked = vec![tree.join(&bin)];
        if !r.variant.is_empty() {
            checked.push(tree.join(format!("usr/lib/postgresql/{major}/lib")));
        }
        let lib_dirs: Vec<PathBuf> = lib.iter().map(|l| tree.join(l)).collect();
        let missing_in = |dirs: &[PathBuf]| {
            let mut all: Vec<String> = Vec::new();
            for d in dirs {
                for m in missing_libraries(d, &lib_dirs) {
                    if !all.contains(&m) {
                        all.push(m);
                    }
                }
            }
            all
        };
        let missing = missing_in(&checked);
        if !missing.is_empty() && p.debian_like() {
            let more = self.add_sonames(&missing, p, &dl, &tree).await?;
            downloads.extend(more);
        }
        for l in &lib {
            soname_links(&tree.join(l))?;
        }
        t64_links(&missing, &lib_dirs)?;
        let missing = missing_in(&checked);
        if !missing.is_empty() {
            bail!(
                "{} {} needs libraries this system does not have: {}; install them with the system's package manager",
                r.engine,
                r.version,
                missing.join(", ")
            );
        }
        if r.engine == Engine::Postgres {
            control_links(&tree.join(format!("usr/share/postgresql/{major}/extension")))?;
        }
        open_up(&tree)?;
        let manifest = Manifest {
            engine: r.engine,
            version: r.version.clone(),
            platform: p.tag(),
            bin: bin.clone(),
            lib: lib.clone(),
            source: r.source.clone(),
            downloads,
            variant: r.variant.clone(),
        };
        std::fs::write(
            tree.join("build.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        let dir_name = format!("{}{}-{}", r.version, variant_tag(&r.variant), p.tag());
        let dest = root.join(r.engine.as_str()).join(&dir_name);
        tokio::fs::create_dir_all(dest.parent().unwrap_or(root)).await?;
        if dest.exists() {
            tokio::fs::remove_dir_all(&dest).await?;
        }
        tokio::fs::rename(&tree, &dest)
            .await
            .with_context(|| format!("cannot move the build into {}", dest.display()))?;
        let b = Build {
            engine: r.engine,
            version: r.version.clone(),
            name: format!("{}/{dir_name}", r.engine),
            bin: dest.join(&bin),
            lib_path: lib.iter().map(|l| dest.join(l)).collect(),
            dir: dest,
            source: r.source.clone(),
            variant: r.variant.clone(),
        };
        self.lock.record(&b.name, &lock::scan(&b.dir)?)?;
        Ok(b)
    }

    async fn distro_index(&self, p: &Platform) -> Vec<Pkg> {
        let mut all = Vec::new();
        for repo in p.distro_repos() {
            if let Ok(pkgs) = debian::index(&repo, p.deb_arch(), &self.cache).await {
                all.extend(pkgs);
            }
        }
        all
    }

    /// The libraries the engine's packages depend on that dpkg does not
    /// have, from the distribution's own repository.
    async fn add_libraries(
        &self,
        pkgs: &[Pkg],
        p: &Platform,
        dl: &Path,
        tree: &Path,
    ) -> anyhow::Result<Vec<String>> {
        let installed = debian::installed();
        let ours: HashSet<String> = pkgs.iter().map(|x| x.name.clone()).collect();
        let mut wanted: Vec<String> = Vec::new();
        let mut queue: Vec<Vec<Vec<String>>> = pkgs.iter().map(|x| x.depends.clone()).collect();
        let mut index: Option<Vec<Pkg>> = None;
        let mut done = Vec::new();
        while let Some(deps) = queue.pop() {
            for alts in deps {
                if alts
                    .iter()
                    .any(|a| installed.contains(a) || ours.contains(a))
                {
                    continue;
                }
                let name = alts[0].clone();
                if !(name.starts_with("lib") || name == "zlib1g") || wanted.contains(&name) {
                    continue;
                }
                if index.is_none() {
                    index = Some(self.distro_index(p).await);
                }
                let Some(pkg) = index
                    .as_ref()
                    .and_then(|i| debian::newest(i, &name))
                    .cloned()
                else {
                    continue;
                };
                wanted.push(name);
                queue.push(pkg.depends.clone());
                let file = debian::fetch(&pkg, dl).await?;
                done.push(format!("{} {} {}", pkg.name, pkg.version, pkg.sha256));
                let keep = library_keeper(p.triplet());
                let tree2 = tree.to_path_buf();
                tokio::task::spawn_blocking(move || debian::unpack(&file, &tree2, &*keep))
                    .await??;
                if wanted.len() > 60 {
                    bail!(
                        "the engine needs more than 60 library packages; install its dependencies with the system's package manager"
                    );
                }
            }
        }
        Ok(done)
    }

    /// Packages for sonames the dynamic linker did not find.
    async fn add_sonames(
        &self,
        sonames: &[String],
        p: &Platform,
        dl: &Path,
        tree: &Path,
    ) -> anyhow::Result<Vec<String>> {
        let index = self.distro_index(p).await;
        let mut pkgs = Vec::new();
        for so in sonames {
            if let Some(pkg) = sources::packages_for_soname(so)
                .iter()
                .find_map(|n| debian::newest(&index, n))
            {
                pkgs.push(pkg.clone());
            }
        }
        let mut done = Vec::new();
        for pkg in &pkgs {
            let file = debian::fetch(pkg, dl).await?;
            done.push(format!("{} {} {}", pkg.name, pkg.version, pkg.sha256));
            let keep = library_keeper(p.triplet());
            let tree2 = tree.to_path_buf();
            tokio::task::spawn_blocking(move || debian::unpack(&file, &tree2, &*keep)).await??;
        }
        if !pkgs.is_empty() {
            done.extend(self.add_libraries(&pkgs, p, dl, tree).await?);
        }
        Ok(done)
    }
}

type Keep = Box<dyn Fn(&Path) -> bool + Send>;

/// What of an engine's packages a database needs: a list of what to keep,
/// not of what to drop. Documentation, manuals, headers, static libraries,
/// translations and JIT bitcode stay out.
fn keeper(engine: Engine, major: &str, triplet: &str) -> Keep {
    let major = major.to_string();
    let triplet = triplet.to_string();
    Box::new(move |path: &Path| {
        let s = path.to_string_lossy();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if s.ends_with(".a")
            || s.contains("/man/")
            || s.contains("/doc/")
            || s.contains("/locale/")
            || s.contains("/include/")
            || s.contains("/bitcode/")
            || name.starts_with("llvmjit")
        {
            return false;
        }
        let lib = format!("usr/lib/{triplet}/");
        match engine {
            Engine::Postgres => {
                s.starts_with(&format!("usr/lib/postgresql/{major}/"))
                    || s.starts_with(&format!("usr/share/postgresql/{major}/"))
                    || (s.starts_with(&lib) && name.contains(".so"))
            }
            Engine::Sqlite => {
                s == "usr/bin/sqlite3" || (s.starts_with(&lib) && name.contains(".so"))
            }
            _ => true,
        }
    })
}

/// Downloads one archive, checks it by the vendor's SHA-256 (or MD5) and
/// unpacks it into `x`. Its tree (the one top directory, or `x`), and the
/// line the build's record keeps of it.
async fn fetch_archive(
    url: &str,
    sha256: Option<&str>,
    md5: Option<&str>,
    dl: &Path,
    x: &Path,
    version: &str,
) -> anyhow::Result<(PathBuf, String)> {
    let file = pm3_common::net::download_async(url, dl, sha256)
        .await
        .map_err(|e| anyhow!("{url}: {e}"))?;
    if let Some(want) = md5 {
        let f2 = file.clone();
        let got = tokio::task::spawn_blocking(move || md5_file(&f2)).await??;
        if !got.eq_ignore_ascii_case(want) {
            bail!(
                "{url} does not match the MD5 its vendor publishes (expected {want}, got {got}); nothing was installed"
            );
        }
    }
    let sum = match sha256 {
        Some(s) => s.to_string(),
        None => pm3_common::net::sha256_file(&file)?,
    };
    let line = format!(
        "{} {version} {sum}",
        pm3_common::net::file_name(url).unwrap_or(url)
    );
    tokio::fs::create_dir_all(x).await?;
    let x2 = x.to_path_buf();
    let xz = url.ends_with(".tar.xz");
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        if xz {
            unpack_tar_xz(&file, &x2)
        } else {
            Ok(pm3_common::archive::unpack_tar_gz(&file, &x2)?)
        }
    })
    .await??;
    // One top directory: its contents are the build.
    let mut top: Vec<PathBuf> = std::fs::read_dir(x)?.flatten().map(|e| e.path()).collect();
    let from = if top.len() == 1 && top[0].is_dir() {
        top.remove(0)
    } else {
        x.to_path_buf()
    };
    Ok((from, line))
}

/// Another archive of a bundle: its programs into the build's `bin/`, its
/// license files into `licenses/<its name>/`.
fn add_part(from: &Path, tree: &Path) -> anyhow::Result<()> {
    let bin = tree.join("bin");
    std::fs::create_dir_all(&bin)?;
    if let Ok(rd) = std::fs::read_dir(from.join("bin")) {
        for e in rd.flatten() {
            let dest = bin.join(e.file_name());
            if e.path().is_file() && !dest.exists() {
                std::fs::rename(e.path(), &dest)?;
            }
        }
    }
    let name = from
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let licenses = tree.join("licenses").join(&name);
    for e in std::fs::read_dir(from)?.flatten() {
        let file = e.file_name().to_string_lossy().to_ascii_uppercase();
        if e.path().is_file() && (file.starts_with("LICENSE") || file.starts_with("THIRD")) {
            std::fs::create_dir_all(&licenses)?;
            std::fs::rename(e.path(), licenses.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// Removes from an unpacked archive what a database does not run.
fn prune(engine: Engine, tree: &Path) -> anyhow::Result<()> {
    let keep: &[&str] = match engine {
        Engine::Valkey => &[
            "valkey-server",
            "valkey-cli",
            "valkey-check-rdb",
            "valkey-check-aof",
        ],
        Engine::Mysql => &["mysqld", "mysql", "mysqladmin", "mysqldump"],
        Engine::Mariadb => &[
            "mariadbd",
            "mariadb",
            "mariadb-admin",
            "mariadb-dump",
            "mariadb-backup",
            "mariadb-install-db",
            "my_print_defaults",
            "resolveip",
            "mbstream",
        ],
        // mongos, the other tools and mongosh's encryption library (under
        // MongoDB's customer agreement, not needed) go.
        Engine::Mongodb => &["mongod", "mongosh", "mongodump", "mongorestore"],
        _ => return Ok(()),
    };
    if matches!(engine, Engine::Mysql | Engine::Mariadb) {
        // Only what the server runs: programs, libraries, messages and the
        // system tables' SQL. Tests (hundreds of MB), manuals, headers,
        // documentation and support scripts go.
        let top_keep = ["bin", "lib", "share", "scripts", "LICENSE", "COPYING"];
        for e in std::fs::read_dir(tree)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !top_keep.contains(&name.as_str()) {
                let p = e.path();
                if p.is_dir() {
                    std::fs::remove_dir_all(&p)?;
                } else {
                    std::fs::remove_file(&p)?;
                }
            }
        }
        for gone in [
            "share/man",
            "share/doc",
            "share/mysql-test",
            "share/sql-bench",
            "lib/pkgconfig",
            // MeCab's Japanese dictionaries for full-text search: 130 MB.
            "lib/mecab",
            "include",
            "mysql-test",
            "sql-bench",
        ] {
            let _ = std::fs::remove_dir_all(tree.join(gone));
        }
        remove_matching(tree, &|p: &Path| {
            let s = p.to_string_lossy();
            s.ends_with(".a") || s.ends_with(".pdb") || s.contains("/debug/")
        })?;
        // MariaDB's plugins: the ones a server may load, not its tests,
        // examples and big engines nobody asked for (RocksDB, Mroonga,
        // Spider, CONNECT, S3: 300+ MB).
        let plugins = tree.join("lib/plugin");
        if engine == Engine::Mariadb && plugins.is_dir() {
            const KEEP: &[&str] = &[
                "auth_ed25519",
                "auth_gssapi",
                "auth_gssapi_client",
                "caching_sha2_password",
                "client_ed25519",
                "dialog",
                "mysql_clear_password",
                "parsec",
                "disks",
                "file_key_management",
                "hashicorp_key_management",
                "ha_archive",
                "ha_blackhole",
                "ha_federatedx",
                "locales",
                "metadata_lock_info",
                "password_reuse_check",
                "provider_bzip2",
                "provider_lz4",
                "provider_lzma",
                "provider_lzo",
                "provider_snappy",
                "query_cache_info",
                "query_response_time",
                "server_audit",
                "simple_password_check",
                "sql_errlog",
                "type_mysql_json",
                "type_mysql_timestamp",
                "zstd",
            ];
            for e in std::fs::read_dir(&plugins)?.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let stem = name.strip_suffix(".so").unwrap_or("");
                if !KEEP.contains(&stem) {
                    let p = e.path();
                    let _ = if p.is_dir() {
                        std::fs::remove_dir_all(&p)
                    } else {
                        std::fs::remove_file(&p)
                    };
                }
            }
            let _ = std::fs::remove_file(tree.join("lib/libgalera_smm.so"));
        }
        strip_debug(tree);
        // mariadb-install-db lives in scripts/ and wants its tools in bin/.
        if engine == Engine::Mariadb && tree.join("scripts/mariadb-install-db").is_file() {
            let _ = std::fs::remove_file(tree.join("bin/mariadb-install-db"));
            std::fs::copy(
                tree.join("scripts/mariadb-install-db"),
                tree.join("bin/mariadb-install-db"),
            )?;
        }
    }
    let bin = tree.join("bin");
    for e in std::fs::read_dir(&bin)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !keep.contains(&name.as_str()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    // valkey-check-rdb and -aof are valkey-server under another name.
    #[cfg(unix)]
    if engine == Engine::Valkey && bin.join("valkey-server").is_file() {
        for name in ["valkey-check-rdb", "valkey-check-aof"] {
            let _ = std::fs::remove_file(bin.join(name));
            std::os::unix::fs::symlink("valkey-server", bin.join(name))?;
        }
    }
    Ok(())
}

/// Debug symbols out of the programs and libraries (MariaDB ships
/// `mariadbd` at 400 MB with them), when the system has `strip`.
fn strip_debug(tree: &Path) {
    let Ok(probe) = std::process::Command::new("strip")
        .arg("--version")
        .output()
    else {
        return;
    };
    if !probe.status.success() {
        return;
    }
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if m.is_dir() {
                walk(&p, out);
            } else if m.is_file() && is_elf(&p) {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(&tree.join("bin"), &mut files);
    walk(&tree.join("lib"), &mut files);
    for chunk in files.chunks(64) {
        let _ = std::process::Command::new("strip")
            .arg("--strip-debug")
            .args(chunk)
            .output();
    }
}

/// Removes files under `dir` that `gone` names.
fn remove_matching(dir: &Path, gone: &dyn Fn(&Path) -> bool) -> anyhow::Result<()> {
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        let meta = std::fs::symlink_metadata(&p)?;
        if meta.is_dir() {
            remove_matching(&p, gone)?;
        } else if gone(&p) {
            std::fs::remove_file(&p)?;
        }
    }
    Ok(())
}

/// Unpacks a `.tar.xz` through a temporary `.tar` beside it: the whole
/// archive never sits in memory.
fn unpack_tar_xz(file: &Path, dest: &Path) -> anyhow::Result<()> {
    let tar = file.with_extension("");
    {
        let input = std::fs::File::open(file)?;
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tar)?);
        lzma_rs::xz_decompress(&mut std::io::BufReader::new(input), &mut out)
            .map_err(|e| anyhow!("{}: {e:?}", file.display()))?;
        use std::io::Write;
        out.flush()?;
    }
    // The archive is no longer needed: its sum is in the record.
    let _ = std::fs::remove_file(file);
    let r =
        pm3_common::archive::unpack_tar(std::io::BufReader::new(std::fs::File::open(&tar)?), dest);
    let _ = std::fs::remove_file(&tar);
    Ok(r?)
}

/// MD5 of a file in hex: what MySQL publishes for its archives.
fn md5_file(path: &Path) -> anyhow::Result<String> {
    use md5::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = md5::Md5::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(pm3_common::net::hex(&h.finalize()))
}

/// Debian 13 and Ubuntu 24.04 renamed some libraries for 64-bit time:
/// `libaio.so.1` is `libaio.so.1t64` there. A link under the old name lets
/// a vendor's build find it.
fn t64_links(missing: &[String], dirs: &[PathBuf]) -> anyhow::Result<()> {
    for so in missing {
        for d in dirs {
            let t64 = d.join(format!("{so}t64"));
            if t64.symlink_metadata().is_ok() && d.join(so).symlink_metadata().is_err() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(format!("{so}t64"), d.join(so))?;
            }
        }
    }
    Ok(())
}

fn library_keeper(triplet: &str) -> Keep {
    let a = format!("usr/lib/{triplet}/");
    let b = format!("lib/{triplet}/");
    Box::new(move |path: &Path| {
        let s = path.to_string_lossy();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        ((s.starts_with(&a) || s.starts_with(&b)) && name.contains(".so") && !s.contains("/gconv/"))
            // Some put theirs straight in usr/lib.
            || (s.starts_with("usr/lib/") && !s["usr/lib/".len()..].contains('/') && name.contains(".so"))
            // Data of the libraries PostGIS uses.
            || s.starts_with("usr/share/proj/")
            || s.starts_with("usr/share/gdal/")
    })
}

/// `libx.so.14` → `libx.so.14.2.3` where only the full name is there; and
/// the libraries the system's alternatives would link into place
/// (`blas/libblas.so.3`).
fn soname_links(dir: &Path) -> anyhow::Result<()> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for sub in rd.flatten().filter(|e| e.path().is_dir()) {
        let Ok(files) = std::fs::read_dir(sub.path()) else {
            continue;
        };
        for f in files.flatten() {
            let n = f.file_name().to_string_lossy().into_owned();
            if n.starts_with("lib")
                && n.contains(".so.")
                && dir.join(&n).symlink_metadata().is_err()
            {
                #[cfg(unix)]
                std::os::unix::fs::symlink(Path::new(&sub.file_name()).join(&n), dir.join(&n))?;
            }
        }
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    for n in &names {
        let Some((stem, ver)) = n.split_once(".so.") else {
            continue;
        };
        let Some(major) = ver.split('.').next().filter(|m| !m.is_empty()) else {
            continue;
        };
        let short = format!("{stem}.so.{major}");
        if short != *n && dir.join(&short).symlink_metadata().is_err() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(n, dir.join(&short))?;
        }
    }
    Ok(())
}

/// `postgis.control` → `postgis-3.control`: the link Debian's alternatives
/// would make, so `CREATE EXTENSION postgis` finds it.
fn control_links(dir: &Path) -> anyhow::Result<()> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = n.strip_suffix(".control") else {
            continue;
        };
        let Some((name, num)) = stem.rsplit_once('-') else {
            continue;
        };
        if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let plain = dir.join(format!("{name}.control"));
        if plain.symlink_metadata().is_err() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&n, &plain)?;
        }
    }
    Ok(())
}

/// Whether version `v` is one `req` takes.
fn fits(engine: Engine, req: &VersionReq, v: &str) -> bool {
    match req {
        VersionReq::Default => true,
        VersionReq::Major(m) => major_of(engine, v) == *m,
        VersionReq::Exact(x) | VersionReq::Pre(x) => v == x,
    }
}

/// `+vector+postgis` in a build's name, or a hash when the list is long.
fn variant_tag(variant: &[String]) -> String {
    if variant.is_empty() {
        return String::new();
    }
    let joined = variant.join("+");
    if joined.len() <= 40
        && joined
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'+')
    {
        format!("+{joined}")
    } else {
        let h = pm3_common::net::sha256_hex(joined.as_bytes());
        format!("+ext{}", &h[..10])
    }
}

/// Sonames the dynamic linker does not find for the programs in `bin`.
pub fn missing_libraries(bin: &Path, lib_path: &[PathBuf]) -> Vec<String> {
    let ld = lib_path
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(":");
    let mut missing: Vec<String> = Vec::new();
    let Ok(entries) = std::fs::read_dir(bin) else {
        return missing;
    };
    for e in entries.flatten() {
        let path = e.path();
        if !is_elf(&path) {
            continue;
        }
        let Ok(out) = std::process::Command::new("ldd")
            .arg(&path)
            .env("LD_LIBRARY_PATH", &ld)
            .output()
        else {
            continue;
        };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((so, rest)) = line.trim().split_once(" => ")
                && rest.trim() == "not found"
                && !missing.iter().any(|m| m == so)
            {
                missing.push(so.to_string());
            }
        }
    }
    missing.sort();
    missing
}

fn is_elf(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == *b"\x7fELF"
}

/// Directories 0755 and files readable by all: databases run as their own
/// users and read the build, never write it.
#[cfg_attr(not(unix), allow(unused_variables))]
fn open_up(dir: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let path = e.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let mode = meta.permissions().mode();
            if meta.is_dir() {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
                open_up(&path)?;
            } else {
                let exec = mode & 0o111 != 0;
                let m = if exec { 0o755 } else { 0o644 };
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(m))?;
            }
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Downloads real builds: `cargo test -p pm3-daemon -- --ignored engines_install`.
    #[tokio::test]
    #[ignore]
    async fn engines_install_from_vendors() {
        let home = std::env::temp_dir().join("pm3-engines-test");
        let store = Store {
            shared: home.join("none"),
            own: home.join("engines"),
            root: false,
            cache: home.join("engines/index-cache"),
            lock: Lock::new(&home),
        };
        let p = Platform::detect();
        for (engine, req) in [
            (Engine::Postgres, VersionReq::Default),
            (Engine::Valkey, VersionReq::Major("9".into())),
            (Engine::Sqlite, VersionReq::Default),
        ] {
            let b = store.ensure(engine, &req, None, &p, &[]).await.unwrap();
            println!(
                "{} {} in {} ({})",
                b.engine,
                b.version,
                b.dir.display(),
                b.source
            );
            store.verify(&b).unwrap();
            let tool = match engine {
                Engine::Postgres => "postgres",
                Engine::Valkey => "valkey-server",
                _ => "sqlite3",
            };
            let out = std::process::Command::new(b.tool(tool))
                .arg("--version")
                .env("LD_LIBRARY_PATH", b.ld_path())
                .output()
                .unwrap();
            println!("{}", String::from_utf8_lossy(&out.stdout));
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            // Found again without the network.
            assert_eq!(store.find(engine, &req, Some(&b.version), &p, &[]), Some(b));
        }
    }
}

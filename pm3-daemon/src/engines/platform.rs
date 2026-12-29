//! Which system pm3 runs on: the distribution (from `/etc/os-release`), its
//! release, the processor, and what that means for engine builds.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    /// `debian`, `ubuntu`, `alpine`, `fedora`, `arch`, `windows`, ...
    pub os: String,
    /// `13`, `24.04`.
    pub version_id: String,
    /// `trixie`, `noble`.
    pub codename: Option<String>,
    /// `ID_LIKE`: `debian`, `rhel fedora`, ...
    pub like: Vec<String>,
    /// `x86_64` or `aarch64`.
    pub arch: &'static str,
}

impl Platform {
    pub fn detect() -> Self {
        let text = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        Self::from_os_release(&text, std::env::consts::ARCH)
    }

    pub fn from_os_release(text: &str, arch: &'static str) -> Self {
        let mut v: HashMap<&str, String> = HashMap::new();
        for line in text.lines() {
            if let Some((k, val)) = line.split_once('=') {
                v.insert(k.trim(), val.trim().trim_matches('"').to_string());
            }
        }
        let os = if cfg!(windows) {
            "windows".to_string()
        } else {
            v.get("ID").cloned().unwrap_or_else(|| "linux".into())
        };
        Platform {
            os,
            version_id: v.get("VERSION_ID").cloned().unwrap_or_default(),
            codename: v
                .get("VERSION_CODENAME")
                .or_else(|| v.get("UBUNTU_CODENAME"))
                .filter(|c| !c.is_empty())
                .cloned(),
            like: v
                .get("ID_LIKE")
                .map(|l| l.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default(),
            arch,
        }
    }

    /// Debian, Ubuntu and their kin: `.deb` packages and dpkg.
    pub fn debian_like(&self) -> bool {
        self.os == "debian" || self.os == "ubuntu" || self.like.iter().any(|l| l == "debian")
    }

    /// Debian's name for the processor.
    pub fn deb_arch(&self) -> &'static str {
        match self.arch {
            "aarch64" => "arm64",
            _ => "amd64",
        }
    }

    /// Where Debian keeps libraries: `x86_64-linux-gnu`.
    pub fn triplet(&self) -> &'static str {
        match self.arch {
            "aarch64" => "aarch64-linux-gnu",
            _ => "x86_64-linux-gnu",
        }
    }

    /// Part of a build's directory name: `debian13-amd64`.
    pub fn tag(&self) -> String {
        let version = self
            .version_id
            .split('.')
            .take(2)
            .collect::<Vec<_>>()
            .join(".");
        format!("{}{}-{}", self.os, version, self.deb_arch())
    }

    /// The version of the C library, as `(major, minor)`.
    pub fn glibc(&self) -> Option<(u32, u32)> {
        let out = std::process::Command::new("ldd")
            .arg("--version")
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let first = text.lines().next()?;
        if !first.contains("GLIBC") && !first.contains("GNU libc") {
            return None;
        }
        let v = first.split_whitespace().last()?;
        let (a, b) = v.split_once('.')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    }

    /// The distribution's own package repositories, for libraries an
    /// engine needs and the system lacks.
    pub fn distro_repos(&self) -> Vec<super::debian::Repo> {
        use super::debian::Repo;
        let Some(code) = self.codename.clone() else {
            return Vec::new();
        };
        let ubuntu = self.os == "ubuntu" || self.like.iter().any(|l| l == "ubuntu");
        if ubuntu {
            let base = if self.arch == "aarch64" {
                "https://ports.ubuntu.com/ubuntu-ports"
            } else {
                "https://archive.ubuntu.com/ubuntu"
            };
            let mut out = Vec::new();
            for suite in [format!("{code}-updates"), code.clone()] {
                for comp in ["main", "universe"] {
                    out.push(Repo::new(base, &suite, comp));
                }
            }
            out
        } else {
            vec![
                Repo::new(
                    "https://deb.debian.org/debian",
                    &format!("{code}-updates"),
                    "main",
                ),
                Repo::new("https://deb.debian.org/debian", &code, "main"),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_is_read() {
        let p = Platform::from_os_release(
            "ID=debian\nVERSION_ID=\"13\"\nVERSION_CODENAME=trixie\n",
            "x86_64",
        );
        assert!(p.debian_like());
        assert_eq!(p.tag(), "debian13-amd64");
        assert_eq!(p.codename.as_deref(), Some("trixie"));
        let u = Platform::from_os_release(
            "ID=ubuntu\nID_LIKE=debian\nVERSION_ID=\"24.04\"\nVERSION_CODENAME=noble\n",
            "aarch64",
        );
        assert_eq!(u.tag(), "ubuntu24.04-arm64");
        assert!(u.distro_repos()[0].base.contains("ports.ubuntu.com"));
    }
}

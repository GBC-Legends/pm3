//! `encrypt-env` of a backup block: each file is sealed with
//! ChaCha20-Poly1305 in 64 KiB chunks (the STREAM construction: a nonce
//! prefix, a chunk counter and a last-chunk flag, so chunks cannot be
//! reordered, dropped or cut off unseen).
//!
//! ```text
//! "PM3SEAL1" | salt (16) | nonce prefix (7) | chunk… | last chunk (shorter than a full one)
//! ```
//!
//! The key is BLAKE3 `derive_key` of the variable's value and the salt, so
//! any passphrase works. Without it a backup cannot be restored.

use anyhow::{Context, anyhow, bail};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand_core::{OsRng, RngCore};
use std::io::{Read, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"PM3SEAL1";
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
pub const SUFFIX: &str = ".enc";

fn cipher(secret: &str, salt: &[u8]) -> ChaCha20Poly1305 {
    let mut material = secret.as_bytes().to_vec();
    material.extend_from_slice(salt);
    let key = blake3::derive_key("pm3 2026-12 backup encryption", &material);
    ChaCha20Poly1305::new(Key::from_slice(&key))
}

fn nonce(prefix: &[u8; 7], n: u32, last: bool) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[..7].copy_from_slice(prefix);
    b[7..11].copy_from_slice(&n.to_be_bytes());
    b[11] = last as u8;
    b
}

/// Reads until `buf` is full or the input ends; how much was read.
fn fill(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut at = 0;
    while at < buf.len() {
        match r.read(&mut buf[at..]) {
            Ok(0) => break,
            Ok(n) => at += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(at)
}

pub fn seal(input: &mut impl Read, out: &mut impl Write, secret: &str) -> anyhow::Result<()> {
    let mut salt = [0u8; 16];
    let mut prefix = [0u8; 7];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut prefix);
    let c = cipher(secret, &salt);
    out.write_all(MAGIC)?;
    out.write_all(&salt)?;
    out.write_all(&prefix)?;
    let mut buf = vec![0u8; CHUNK];
    let mut n: u32 = 0;
    loop {
        let got = fill(input, &mut buf)?;
        // A full chunk is never the last: the last is shorter, even empty.
        let last = got < CHUNK;
        let sealed = c
            .encrypt(Nonce::from_slice(&nonce(&prefix, n, last)), &buf[..got])
            .map_err(|_| anyhow!("encryption failed"))?;
        out.write_all(&sealed)?;
        if last {
            return Ok(());
        }
        n = n
            .checked_add(1)
            .ok_or_else(|| anyhow!("the backup is too big to encrypt"))?;
    }
}

pub fn open(input: &mut impl Read, out: &mut impl Write, secret: &str) -> anyhow::Result<()> {
    let mut head = [0u8; 8 + 16 + 7];
    if fill(input, &mut head)? < head.len() || &head[..8] != MAGIC {
        bail!("not a backup pm3 encrypted");
    }
    let c = cipher(secret, &head[8..24]);
    let prefix: [u8; 7] = head[24..31].try_into().expect("7 bytes");
    let mut buf = vec![0u8; CHUNK + TAG];
    let mut n: u32 = 0;
    loop {
        let got = fill(input, &mut buf)?;
        let last = got < CHUNK + TAG;
        if got < TAG {
            bail!("the backup is cut off");
        }
        let plain = c
            .decrypt(Nonce::from_slice(&nonce(&prefix, n, last)), &buf[..got])
            .map_err(|_| {
                anyhow!("the backup cannot be decrypted: a wrong key, or the file was changed")
            })?;
        out.write_all(&plain)?;
        if last {
            return Ok(());
        }
        n += 1;
    }
}

/// Seals `src` into `dest` (0600, synced).
pub fn seal_file(src: &Path, dest: &Path, secret: &str) -> anyhow::Result<()> {
    let mut input = std::io::BufReader::new(
        std::fs::File::open(src).with_context(|| src.display().to_string())?,
    );
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let file = o.open(dest)?;
    let mut out = std::io::BufWriter::new(file);
    seal(&mut input, &mut out, secret)?;
    let file = out.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    Ok(())
}

pub fn open_file(src: &Path, dest: &Path, secret: &str) -> anyhow::Result<()> {
    let mut input = std::io::BufReader::new(
        std::fs::File::open(src).with_context(|| src.display().to_string())?,
    );
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut out = std::io::BufWriter::new(o.open(dest)?);
    let r = open(&mut input, &mut out, secret);
    if r.is_err() {
        drop(out);
        let _ = std::fs::remove_file(dest);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(len: usize) {
        let data: Vec<u8> = (0..len).map(|i| (i * 7 % 251) as u8).collect();
        let mut sealed = Vec::new();
        seal(&mut &data[..], &mut sealed, "k").unwrap();
        let mut back = Vec::new();
        open(&mut &sealed[..], &mut back, "k").unwrap();
        assert_eq!(back, data, "{len}");
        // A wrong key, a cut-off file, a changed byte: all refused.
        assert!(open(&mut &sealed[..], &mut Vec::new(), "x").is_err());
        if sealed.len() > 31 + CHUNK + TAG {
            assert!(open(&mut &sealed[..31 + CHUNK + TAG], &mut Vec::new(), "k").is_err());
        }
        let mut bad = sealed.clone();
        let i = bad.len() - 1;
        bad[i] ^= 1;
        assert!(open(&mut &bad[..], &mut Vec::new(), "k").is_err());
    }

    #[test]
    fn sealed_and_opened() {
        for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK] {
            round(len);
        }
    }
}

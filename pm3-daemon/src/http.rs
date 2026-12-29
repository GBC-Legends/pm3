//! A small HTTP/1.1 client for what the daemon sends out (alerts, OTLP,
//! VictoriaMetrics): one request per connection, TLS by rustls with the
//! system's roots (or the usual authorities). Nothing is downloaded here:
//! downloads go through dsync.

use anyhow::{Context, anyhow, bail};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub struct Url {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// With the query: `/v1/metrics?x=1`.
    pub path: String,
}

impl Url {
    pub fn parse(url: &str) -> anyhow::Result<Self> {
        let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            bail!("'{url}' is not an http(s):// URL");
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], rest[i..].to_string()),
            None => (rest, "/".to_string()),
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = if let Some(h) = authority.strip_prefix('[') {
            let (h, rest) = h
                .split_once(']')
                .ok_or_else(|| anyhow!("'{url}': bad address"))?;
            let port = rest.strip_prefix(':').map(str::parse).transpose()?;
            (h.to_string(), port)
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (
                    h.to_string(),
                    Some(p.parse().with_context(|| format!("'{url}': bad port"))?),
                ),
                None => (authority.to_string(), None),
            }
        };
        if host.is_empty() {
            bail!("'{url}' names no host");
        }
        Ok(Url {
            port: port.unwrap_or(if tls { 443 } else { 80 }),
            tls,
            host,
            path,
        })
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if roots.is_empty() {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        // ring, as dsync-core: aws-lc would bring a C build.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    })
    .clone()
}

/// The status and (the start of) the body of an answer.
pub struct Answer {
    pub status: u16,
    pub body: String,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// `POST url` with `body`; at most `timeout` in all.
pub async fn post(
    url: &str,
    content_type: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
) -> anyhow::Result<Answer> {
    tokio::time::timeout(timeout, request("POST", url, content_type, headers, body))
        .await
        .map_err(|_| anyhow!("{}: no answer in {}s", host_of(url), timeout.as_secs()))?
}

fn host_of(url: &str) -> String {
    Url::parse(url)
        .map(|u| u.host)
        .unwrap_or_else(|_| url.to_string())
}

async fn request(
    method: &str,
    url: &str,
    content_type: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> anyhow::Result<Answer> {
    let u = Url::parse(url)?;
    let tcp = tokio::net::TcpStream::connect((u.host.as_str(), u.port))
        .await
        .with_context(|| format!("{}:{}", u.host, u.port))?;
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: pm3/{}\r\nConnection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n",
        u.path,
        u.host,
        env!("CARGO_PKG_VERSION"),
        body.len()
    );
    for (k, v) in headers {
        if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            bail!("a header has a line break");
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    if u.tls {
        let name = rustls::pki_types::ServerName::try_from(u.host.clone())
            .map_err(|_| anyhow!("'{}' is not a host name", u.host))?;
        let tls = tokio_rustls::TlsConnector::from(tls_config())
            .connect(name, tcp)
            .await
            .with_context(|| format!("TLS with {}", u.host))?;
        exchange(tls, head.as_bytes(), body).await
    } else {
        exchange(tcp, head.as_bytes(), body).await
    }
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    head: &[u8],
    body: &[u8],
) -> anyhow::Result<Answer> {
    s.write_all(head).await?;
    s.write_all(body).await?;
    s.flush().await?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match s.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > 64 * 1024 {
                    break;
                }
            }
            // Servers that close TLS without notice: what came is enough.
            Err(e) if !buf.is_empty() && e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let status_line = text.lines().next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            anyhow!(
                "not an HTTP answer: {}",
                status_line.chars().take(80).collect::<String>()
            )
        })?;
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.chars().take(300).collect())
        .unwrap_or_default();
    Ok(Answer { status, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = Url::parse("https://otel.example.com:4318/v1/metrics").unwrap();
        assert!(u.tls && u.host == "otel.example.com" && u.port == 4318 && u.path == "/v1/metrics");
        let u = Url::parse("http://vm:8428").unwrap();
        assert!(!u.tls && u.port == 8428 && u.path == "/");
        let u = Url::parse("http://[::1]:9/x?y=1").unwrap();
        assert!(u.host == "::1" && u.port == 9 && u.path == "/x?y=1");
        assert!(Url::parse("ftp://x").is_err());
    }

    #[tokio::test]
    async fn posts_to_a_local_server() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req.starts_with("POST /hook HTTP/1.1"), "{req}");
            assert!(
                req.contains("X-Key: 1") && req.ends_with("{\"a\":1}"),
                "{req}"
            );
            s.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        });
        let a = post(
            &format!("http://127.0.0.1:{port}/hook"),
            "application/json",
            &[("X-Key".into(), "1".into())],
            b"{\"a\":1}",
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(a.status, 204);
    }
}

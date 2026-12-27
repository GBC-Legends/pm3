use std::convert::Infallible;
use std::io::{self, Write};

use crate::metrics::metrics_service::MetricsService;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::response::Response;
use axum::routing::get;
use rand::{Rng, distributions::Alphanumeric};
use tokio::sync::mpsc;
use tokio::time::{Duration, interval};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tower_http::cors::CorsLayer;

use crate::logging::LogChunk;
use crate::logging::logging_service::LoggingService;
use crate::logging::logging_subscription::{LoggingSubscriptionAction, SUB_QUEUE_LEN};

#[derive(Clone)]
pub struct ExposingService {
    address: String,
    port: u16,
    shared_logging: mpsc::Sender<LoggingSubscriptionAction>,
}

impl ExposingService {
    pub fn init(
        address: impl Into<String>,
        port: u16,
        shared_logging: mpsc::Sender<LoggingSubscriptionAction>,
    ) -> Self {
        Self {
            address: address.into(),
            port,
            shared_logging,
        }
    }

    pub async fn dispatch(&self, listener: tokio::net::TcpListener) -> anyhow::Result<()> {
        let cors = CorsLayer::new()
            .allow_origin(tower_http::cors::Any)
            .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
            .allow_headers(tower_http::cors::Any);

        let app = Router::new()
            .route("/api/v1/healthz", get(Self::healthz))
            .route("/api/v1/list", get(Self::list))
            .route("/api/v1/get_metrics/{external_id}", get(Self::get_metrics))
            .route(
                "/api/v1/get_metrics_compressed/{external_id}",
                get(Self::get_metrics_compressed),
            )
            .route("/api/v1/subscribe_logs", get(Self::subscribe_logs))
            .layer(cors)
            .with_state(self.clone());

        println!(
            "ExposingService is listening on {}:{}",
            self.address, self.port
        );
        axum::serve(listener, app).await?;
        Ok(())
    }

    async fn healthz() -> &'static str {
        "ok"
    }

    fn text(status: StatusCode, body: String) -> Response {
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(body.into())
            .unwrap()
    }

    async fn list(State(_state): State<ExposingService>) -> Response {
        match MetricsService::processes().await {
            Ok(all) => {
                let body: String = all
                    .into_iter()
                    .map(|(id, name)| format!("{id}: {name}\n"))
                    .collect();
                Self::text(StatusCode::OK, body)
            }
            Err(e) => Self::text(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        }
    }

    async fn subscribe_logs(State(state): State<ExposingService>, uri: Uri) -> Response {
        let params = match Self::parse_programs_and_line_from_query(uri.query().unwrap_or("")) {
            Some(params) => params,
            None => {
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                    .body(Body::from("invalid query"))
                    .unwrap();
            }
        };

        let shared_logging = state.shared_logging.clone();

        let (tx_stream, rx_stream) = mpsc::unbounded_channel::<Result<Bytes, Infallible>>();

        tokio::spawn(async move {
            let ids: Vec<u64> = params.0.iter().filter_map(|p| p.parse().ok()).collect();
            let lines = params.1.min(pm3_common::protocol::MAX_LOG_LINES) as usize;

            // Past lines first, read in their own task as `pm3 logs` does.
            let (tail_tx, mut tail_rx) = mpsc::channel(SUB_QUEUE_LEN);
            let tail_ids = ids.clone();
            tokio::spawn(async move {
                for idx in tail_ids {
                    if !LoggingService::send_tail(idx, lines, &tail_tx).await {
                        return;
                    }
                }
            });
            while let Some(Ok(LogChunk::Line(line))) = tail_rx.recv().await {
                if tx_stream.send(Ok(Bytes::from(line))).is_err() {
                    return;
                }
            }

            let (tx_logs, mut rx_logs) = mpsc::channel::<LogChunk>(SUB_QUEUE_LEN);

            let sub_id: String = rand::thread_rng()
                .sample_iter(&Alphanumeric)
                .take(5)
                .map(char::from)
                .collect();

            let subscription = LoggingSubscriptionAction::Subscribe {
                id: sub_id.clone(),
                tx: tx_logs,
                programs: ids.into_iter().collect(),
            };

            if shared_logging.send(subscription).await.is_err() {
                let _ = tx_stream.send(Ok(Bytes::from_static(b"eof\n")));
                return;
            }

            let mut ping = interval(Duration::from_secs(15));
            ping.tick().await;

            loop {
                tokio::select! {
                    _ = ping.tick() => {
                        if tx_stream.send(Ok(Bytes::from_static(b"ping\n"))).is_err() {
                            println!("client disconnected by ping, unsubscribing: {sub_id}");
                            let _ = shared_logging
                                .send(LoggingSubscriptionAction::Unsubscribe {
                                    id: sub_id.clone(),
                                })
                                .await;
                            return;
                        }
                    }

                    maybe_chunk = rx_logs.recv() => {
                        match maybe_chunk {
                            Some(LogChunk::Line(line)) => {
                                let mut out = line;
                                if !out.ends_with('\n') {
                                    out.push('\n');
                                }

                                if tx_stream.send(Ok(Bytes::from(out))).is_err() {
                                    println!("client disconnected, unsubscribing: {sub_id}");
                                    let _ = shared_logging
                                        .send(LoggingSubscriptionAction::Unsubscribe {
                                            id: sub_id.clone(),
                                        })
                                        .await;
                                    return;
                                }
                            }
                            Some(LogChunk::Eof) => {
                                let _ = tx_stream.send(Ok(Bytes::from_static(b"eof\n")));
                                let _ = shared_logging
                                    .send(LoggingSubscriptionAction::Unsubscribe {
                                        id: sub_id.clone(),
                                    })
                                    .await;
                                return;
                            }
                            Some(LogChunk::Ping) => {}
                            None => {
                                println!("subscription source closed, unsubscribing: {sub_id}");
                                let _ = shared_logging
                                    .send(LoggingSubscriptionAction::Unsubscribe {
                                        id: sub_id.clone(),
                                    })
                                    .await;

                                let _ = tx_stream.send(Ok(Bytes::from_static(b"eof\n")));
                                return;
                            }
                        }
                    }
                }
            }
        });

        let stream = UnboundedReceiverStream::new(rx_stream);
        let body = Body::from_stream(stream);

        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))
            .body(body)
            .unwrap()
    }

    fn parse_programs_and_line_from_query(query: &str) -> Option<(Vec<String>, u64)> {
        let mut programs: Vec<String> = Vec::new();
        let mut lines: u64 = 15;

        if query.is_empty() {
            return Some((programs, lines));
        }

        for pair in query.split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };

            if key == "p" {
                if value.parse::<u64>().is_ok() {
                    programs.push(value.to_string());
                }
            } else if key == "lines" {
                if let Ok(line) = value.parse::<u64>() {
                    lines = line;
                }
            }
        }

        Some((programs, lines))
    }

    async fn get_metrics(
        State(_state): State<ExposingService>,
        Path(external_id): Path<u64>,
        uri: Uri,
    ) -> Response {
        let since = uri
            .query()
            .and_then(Self::parse_since_from_query)
            .unwrap_or(0);
        match MetricsService::history(external_id, since).await {
            Ok(points) => {
                let body: String = points
                    .into_iter()
                    .map(|p| format!("{}: {:.1}, {}\n", p.ts, p.cpu_x10 as f64 / 10.0, p.mem_kib))
                    .collect();
                Self::text(StatusCode::OK, body)
            }
            Err(e) => Self::text(StatusCode::NOT_FOUND, e.to_string()),
        }
    }

    fn parse_since_from_query(query: &str) -> Option<i64> {
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=')?;
            if key == "since" {
                if let Ok(v) = value.parse::<i64>() {
                    return Some(v);
                }
            }
        }

        None
    }

    async fn get_metrics_compressed(
        State(_state): State<ExposingService>,
        Path(external_id): Path<u64>,
        uri: Uri,
    ) -> Response {
        let since = uri
            .query()
            .and_then(Self::parse_since_from_query)
            .unwrap_or(0);

        let points = match MetricsService::history(external_id, since).await {
            Ok(points) => points,
            Err(e) => return Self::text(StatusCode::NOT_FOUND, e.to_string()),
        };

        let (tx, rx) = mpsc::unbounded_channel::<Result<Bytes, Infallible>>();

        tokio::task::spawn_blocking(move || {
            if let Err(err) = Self::stream_metrics_zstd(points, tx) {
                eprintln!("get_metrics_bin error: {}", err);
            }
        });

        let stream = UnboundedReceiverStream::new(rx);
        let body = Body::from_stream(stream);

        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header("x-pm3-format", "pm3-metrics-v1")
            .header("x-pm3-compression", "zstd")
            .body(body)
            .unwrap()
    }

    fn stream_metrics_zstd(
        points: Vec<crate::metrics::metrics_service::MetricsPoint>,
        tx: mpsc::UnboundedSender<Result<Bytes, Infallible>>,
    ) -> Result<(), String> {
        let writer = ChunkedBytesWriter::new(tx, 32 * 1024);
        let mut encoder = zstd::stream::write::Encoder::new(writer, 3)
            .map_err(|e| format!("zstd encoder init error: {}", e))?;

        // stream header: magic[4] = PM3M, version[1] = 1, record_size[1] = 14
        encoder
            .write_all(b"PM3M\x01\x0E")
            .map_err(|e| format!("zstd write header error: {}", e))?;

        let mut rec = [0u8; 14];
        for p in points {
            Self::encode_metric_record(p.ts.max(0) as u64, p.cpu_x10, p.mem_kib, &mut rec);
            encoder
                .write_all(&rec)
                .map_err(|e| format!("zstd write record error: {}", e))?;
        }

        let mut writer = encoder
            .finish()
            .map_err(|e| format!("zstd finish error: {}", e))?;
        writer
            .finish()
            .map_err(|e| format!("chunk writer finish error: {}", e))?;
        Ok(())
    }

    #[inline]
    fn encode_metric_record(ts: u64, cpu_x10: u16, mem_kib: u32, out: &mut [u8; 14]) {
        out[0..8].copy_from_slice(&ts.to_le_bytes());
        out[8..10].copy_from_slice(&cpu_x10.to_le_bytes());
        out[10..14].copy_from_slice(&mem_kib.to_le_bytes());
    }
}

struct ChunkedBytesWriter {
    tx: mpsc::UnboundedSender<Result<Bytes, Infallible>>,
    buf: Vec<u8>,
    chunk_size: usize,
}

impl ChunkedBytesWriter {
    fn new(tx: mpsc::UnboundedSender<Result<Bytes, Infallible>>, chunk_size: usize) -> Self {
        Self {
            tx,
            buf: Vec::with_capacity(chunk_size * 2),
            chunk_size,
        }
    }

    fn flush_chunk(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }

        let bytes = Bytes::from(std::mem::take(&mut self.buf));

        self.tx
            .send(Ok(bytes))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "receiver dropped"))?;

        self.buf = Vec::with_capacity(self.chunk_size * 2);
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.flush_chunk()
    }
}

impl Write for ChunkedBytesWriter {
    fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(src);

        if self.buf.len() >= self.chunk_size {
            self.flush_chunk()?;
        }

        Ok(src.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_chunk()
    }
}

mod alerts;
#[cfg(feature = "http-api")]
mod api;
mod command_handler;
mod daemon_config;
mod databases;
mod disk;
mod engines;
mod export;
mod http;
mod logging;
mod metrics;
mod models;
mod notices;
mod process_runner;
mod rules;
mod scheduler;
mod utils;

#[cfg(feature = "http-api")]
use crate::api::metrics_exposing_service::ExposingService;
use crate::command_handler::commands::RunnerCommand;
use crate::logging::logging_service::LoggingService;
use crate::metrics::metrics_service::MetricsService;

use command_handler::tcp_listener::TcpCommandHandler;
use process_runner::runner;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub async fn start_application() -> anyhow::Result<()> {
    let shutdown_signal = shutdown_signal()?;
    let home = utils::pm3_safe_dir::pm3_home_dir_safe();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700))?;
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join("daemon.lock"))?;
    lock.try_lock().map_err(|e| {
        anyhow::anyhow!(
            "a daemon already owns {} or it cannot be locked: {e}",
            home.display()
        )
    })?;
    let (pm3_cfg, cli_listener, api_listener) = daemon_config::DaemonConfig::new()?;

    let (logging_rx, logging_subs_tx, logging_subs_rx) = LoggingService::init();

    // Before any process exists: processes set their timers as they are made.
    let mut timers = scheduler::init();
    let (mut pm3_runner, processes) = runner::ProcessRunner::init(logging_subs_tx.clone());

    let metrics_rx = MetricsService::init(processes);

    let (tx, mut rx) = mpsc::channel::<RunnerCommand>(5);
    runner::set_queue(tx.clone());
    let tcp = TcpCommandHandler::new(&pm3_cfg, tx, cli_listener).await?;
    #[cfg(feature = "http-api")]
    let http_api = match api_listener {
        Some(listener) => Some((
            ExposingService::init(
                &pm3_cfg.metrics_api_addr,
                pm3_cfg.metrics_api_port,
                logging_subs_tx.clone(),
            ),
            tokio::net::TcpListener::from_std(listener)?,
        )),
        None => None,
    };
    #[cfg(not(feature = "http-api"))]
    let _: Option<std::net::TcpListener> = api_listener;
    let (stop_logs_tx, stop_logs_rx) = oneshot::channel();
    let mut logging_task = tokio::spawn(LoggingService::dispatch(
        logging_rx,
        logging_subs_rx,
        stop_logs_rx,
    ));
    let metrics_task = tokio::spawn(MetricsService::dispatch(metrics_rx));

    engines::commands::keep_clean();
    alerts::start();
    disk::start();
    export::start();
    metrics::server::start();
    let restore_result = if std::env::var("PM3_RESTORE").as_deref() == Ok("1") {
        pm3_runner.restore().await
    } else {
        Ok(())
    };

    let (stop_runner_tx, stop_runner_rx) = oneshot::channel();
    let mut runner_task = tokio::spawn(async move {
        pm3_runner
            .dispatch(&mut rx, &mut timers, stop_runner_rx)
            .await;
        pm3_runner.shutdown().await
    });

    let serving_result: anyhow::Result<()> = async {
        restore_result?;
        pm3_cfg.publish()?;
        println!("PM3 daemon ready; user state: {}", home.display());
        tokio::select! {
            biased;
            result = shutdown_signal => result.map_err(Into::into),
            result = tcp.run() => result,
            result = serve_http_api(
                #[cfg(feature = "http-api")]
                http_api,
            ) => result,
        }
    }
    .await;
    drop(tcp);

    // Stop accepting commands, terminate applications, then drain their pipes.
    // Each application gets its own kill-timeout-ms (the runner tells systemd
    // to wait that long); this bound only guards against a hang.
    let _ = stop_runner_tx.send(());
    let runner_bound =
        Duration::from_millis(pm3_common::config::MAX_KILL_TIMEOUT_MS + runner::SHUTDOWN_MARGIN_MS);
    let runner_result = match tokio::time::timeout(runner_bound, &mut runner_task).await {
        Ok(result) => result.map_err(anyhow::Error::from).and_then(|r| r),
        Err(error) => {
            runner_task.abort();
            Err(anyhow::anyhow!("process shutdown timed out: {error}"))
        }
    };
    let readers_result =
        match tokio::time::timeout(Duration::from_secs(5), LoggingService::drain_readers()).await {
            Ok(result) => result,
            Err(error) => Err(anyhow::anyhow!("log pipe drain timed out: {error}")),
        };
    LoggingService::close_input();
    let _ = stop_logs_tx.send(());
    let logs_result = match tokio::time::timeout(Duration::from_secs(5), &mut logging_task).await {
        Ok(result) => result.map_err(anyhow::Error::from).and_then(|r| r),
        Err(error) => {
            logging_task.abort();
            Err(anyhow::anyhow!("final log flush timed out: {error}"))
        }
    };
    metrics_task.abort();
    let _ = metrics_task.await;
    MetricsService::shutdown().await;

    // Report failures only after every cleanup stage has been attempted.
    let mut failure = None;
    for result in [serving_result, runner_result, readers_result, logs_result] {
        if let Err(error) = result {
            eprintln!("[pm3] shutdown error: {error:#}");
            failure = Some(error);
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    println!("PM3 shutdown complete; log pipes drained and files flushed");
    Ok(())
}

#[cfg(feature = "http-api")]
async fn serve_http_api(
    api: Option<(ExposingService, tokio::net::TcpListener)>,
) -> anyhow::Result<()> {
    match api {
        Some((service, listener)) => service.dispatch(listener).await,
        None => std::future::pending().await,
    }
}

/// Without the `http-api` feature there is nothing to serve; never completes.
#[cfg(not(feature = "http-api"))]
async fn serve_http_api() -> anyhow::Result<()> {
    std::future::pending().await
}

fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = std::io::Result<()>>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        // Register before restoring applications, so early TERM/INT is queued.
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        Ok(async move {
            tokio::select! {
                _ = terminate.recv() => {},
                _ = interrupt.recv() => {},
            }
            Ok(())
        })
    }
    #[cfg(not(unix))]
    {
        Ok(async { tokio::signal::ctrl_c().await })
    }
}

/// `0.8.0 (backups)`: the version and the cargo features this build has.
pub fn version_line() -> String {
    let features: Vec<&str> = [("backups", cfg!(feature = "backups"))]
        .into_iter()
        .filter_map(|(name, on)| on.then_some(name))
        .collect();
    if features.is_empty() {
        env!("CARGO_PKG_VERSION").to_string()
    } else {
        format!("{} ({})", env!("CARGO_PKG_VERSION"), features.join(", "))
    }
}

/// `pm3-daemon --self-test`: run by `pm3 update` with a new build before it
/// replaces the old one. Reads the account's files without changing them
/// and says whether this build understands every one. Exit code 0: yes.
pub fn self_test() -> i32 {
    use pm3_common::daemon_files::Settings;
    use pm3_common::kdl_config;
    let home = pm3_common::paths::pm3_home_dir();
    let mut bad = Vec::new();
    let settings = home.join("pm3.kdl");
    if let Ok(text) = std::fs::read_to_string(&settings)
        && let Err(problems) = Settings::parse(&text)
    {
        for p in problems {
            bad.push(format!("{}: {p}", settings.display()));
        }
    }
    let mut definitions = 0;
    let configs = home.join("configs");
    let mut paths: Vec<_> = std::fs::read_dir(&configs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "kdl"))
        .collect();
    paths.sort();
    for path in paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| kdl_config::read_file(&t, &stem).map(|_| ()))
        {
            Ok(()) => definitions += 1,
            Err(e) => bad.push(format!("{}: {e}", path.display())),
        }
    }
    if bad.is_empty() {
        println!(
            "pm3-daemon {} reads {} ({definitions} definitions)",
            version_line(),
            home.display()
        );
        0
    } else {
        eprintln!("pm3-daemon {} cannot read:", version_line());
        for b in bad {
            eprintln!("  {b}");
        }
        1
    }
}

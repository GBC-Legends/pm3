use pm3_daemon::start_application;

// The daemon spends nearly all its time waiting on sockets, pipes and timers.
// One thread runs every task; log pipes and file IO go to tokio's blocking
// pool, which starts threads on demand and stops them after 10 s idle.
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--version"] {
        println!("pm3-daemon {}", pm3_daemon::version_line());
        return;
    }
    if args.as_slice() == ["--self-test"] {
        std::process::exit(pm3_daemon::self_test());
    }
    if !args.is_empty() {
        eprintln!("Usage: pm3-daemon [--version | --self-test]");
        std::process::exit(2);
    }
    match start_application().await {
        Ok(_) => {}
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
    };
}

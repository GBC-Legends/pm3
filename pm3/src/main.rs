use clap::Parser;
use pm3::Cli;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Asked by the installer to tell which service layout this build expects.
    if args.len() == 2 && args[1] == "--installation-model" {
        println!("per-user-systemd-v1");
        return;
    }

    pm3::run(Cli::parse())
}

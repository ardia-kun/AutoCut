use autocut::cli::run_cli;
use autocut::daemon::run_daemon;
use autocut::EnvPaths;
use std::path::Path;

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    let argv0 = args.first().cloned().unwrap_or_default();
    let bin_name = Path::new(&argv0)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("autocut");

    let paths = EnvPaths::from_env();

    if bin_name == "autocutd" {
        if let Err(e) = run_daemon(&paths) {
            eprintln!("autocutd error: {}", e);
            std::process::exit(1);
        }
        return;
    }

    let cli_args = if args.len() > 1 {
        args.drain(1..).collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    let code = run_cli(&cli_args, &paths);
    if code != 0 {
        std::process::exit(code);
    }
}

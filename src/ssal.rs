#[cfg(unix)]
mod cli;
#[cfg(unix)]
use ssal::shell_transport as shell_client;

#[cfg(unix)]
fn main() {
    use ssal::unix::{send, Response, ROOT};
    use std::io::{self, BufRead, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match cli::parse(&args) {
        Ok(action) => action,
        Err(e) => {
            eprintln!("ssal: {e}\nTry 'ssal --help' for more information.");
            std::process::exit(2);
        }
    };
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let output = match action {
            cli::Action::Shell { profile, command } => {
                let code = shell_client::run(profile.as_deref(), &command)?;
                std::process::exit(code);
            }
            cli::Action::Help(command) => cli::help(command.as_deref()),
            cli::Action::Version => format!("ssal {}", env!("CARGO_PKG_VERSION")),
            cli::Action::Probe => {
                let internal = args[0] == "--lock-probe-child";
                if !ssal::lock_namespace_probe::cli(&args[1..], internal)? {
                    std::process::exit(1);
                }
                return Ok(());
            }
            cli::Action::Relay(relay_args) => run_relay_command(&relay_args)?,
            cli::Action::Request(request, path) => {
                let file = path
                    .map(|path| {
                        std::fs::File::open(&path).map_err(|e| format!("cannot open '{path}': {e}"))
                    })
                    .transpose()?;
                let mut stream = UnixStream::connect(format!("{ROOT}/run/ssald.sock"))
                    .map_err(|e| format!("cannot connect to ssald: {e}"))?;
                send(&mut stream, &request, file.as_ref().map(AsRawFd::as_raw_fd))?;
                let mut stream = io::BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line)?;
                let response: Response = serde_json::from_str(&line)?;
                if !response.ok {
                    return Err(response.message.into());
                }
                if matches!(request.command.as_str(), "logcat" | "logcat-dump") {
                    io::copy(&mut stream, &mut io::stdout().lock())?;
                    return Ok(());
                }
                response.message
            }
        };
        writeln!(io::stdout().lock(), "{output}")?;
        Ok(())
    })();
    if let Err(e) = result {
        if e.downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
        {
            return;
        }
        eprintln!("ssal: {e}");
        std::process::exit(1);
    }
}
#[cfg(unix)]
fn run_relay_command(args: &[String]) -> Result<String, Box<dyn std::error::Error>> {
    use std::path::Path;
    let root = Path::new(ssal::unix::ROOT);
    match args.first().map(String::as_str) {
        Some("status") if args.len() == 1 => {
            let status = ssal::relay::daemon::query_status(root);
            Ok(serde_json::to_string(&status)?)
        }
        Some("list") if args.len() == 1 => {
            let apps = ssal::relay::allowlist::load_allowlist(root);
            Ok(serde_json::to_string(&apps)?)
        }
        Some("list-installed") if args.len() == 1 => {
            let apps = ssal::relay::allowlist::list_installed_packages()?;
            Ok(serde_json::to_string(&apps)?)
        }
        Some("allow") if args.len() == 2 => {
            let app = ssal::relay::allowlist::allow_package(root, &args[1])?;
            Ok(serde_json::to_string(&app)?)
        }
        Some("revoke") if args.len() == 2 => {
            let removed = ssal::relay::allowlist::revoke_package(root, &args[1])?;
            Ok(serde_json::json!({
                "package_name": args[1],
                "removed": removed
            })
            .to_string())
        }
        Some("stop-for-restart") if args.len() == 1 => {
            let msg = ssal::relay::daemon::stop_daemon(root)?;
            Ok(msg)
        }
        _ => Err(
            "Usage: ssal relay <status|list|list-installed|allow PKG|revoke PKG|stop-for-restart>"
                .into(),
        ),
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("ssal: requires Android/Linux");
    std::process::exit(1);
}

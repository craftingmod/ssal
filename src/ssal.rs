#[cfg(unix)]
mod cli;
#[cfg(unix)]
use ssal::shell_transport as shell_client;

#[cfg(unix)]
fn main() {
    use std::io::{self, Write};
    use std::os::fd::AsRawFd;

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
            cli::Action::Avc(action) => {
                if std::env::var(ssal::ipc::APP_RELAY_ENV).as_deref() == Ok("1") {
                    return Err("run 'ssal avc' directly on the Host".into());
                }
                return run_avc_command(action);
            }
            cli::Action::Relay(relay_args) => run_relay_command(&relay_args)?,
            cli::Action::AddFd(request) => {
                send_daemon_request(&request, Some(std::io::stdin().as_raw_fd()))?
            }
            cli::Action::Request(mut request, path) => {
                request.from_app_relay = request.command == "start"
                    && std::env::var(ssal::ipc::APP_RELAY_ENV).as_deref() == Ok("1");
                let file = path
                    .map(|path| {
                        std::fs::File::open(&path).map_err(|e| format!("cannot open '{path}': {e}"))
                    })
                    .transpose()?;
                send_daemon_request(&request, file.as_ref().map(AsRawFd::as_raw_fd))?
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
fn run_avc_command(action: cli::Avc) -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, io, path::Path};

    let instance = Path::new("/sys/kernel/tracing/instances/ssal-avc");
    let enable = instance.join("events/avc/selinux_audited/enable");
    let write = |path: &Path, value: &str| -> Result<(), String> {
        use io::Write;
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|mut file| file.write_all(value.as_bytes()))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    };
    match action {
        cli::Avc::On => {
            match fs::create_dir(instance) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("cannot create {}: {e}", instance.display()).into()),
            }
            write(&instance.join("tracing_on"), "1\n")?;
            write(&enable, "1\n")?;
        }
        cli::Avc::Log => {
            let trace = instance.join("trace");
            let mut file = fs::File::open(&trace)
                .map_err(|e| format!("cannot open {}: {e}", trace.display()))?;
            io::copy(&mut file, &mut io::stdout().lock())?;
        }
        cli::Avc::Off => {
            if instance.try_exists()? {
                write(&enable, "0\n")?;
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn send_daemon_request(
    request: &ssal::unix::Request,
    fd: Option<std::os::fd::RawFd>,
) -> Result<String, Box<dyn std::error::Error>> {
    use ssal::unix::{send, Response, ROOT};
    use std::io::{self, BufRead};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(format!("{ROOT}/run/ssald.sock"))
        .map_err(|e| format!("cannot connect to ssald: {e}"))?;
    send(&mut stream, request, fd)?;
    let mut stream = io::BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line)?;
    let response: Response = serde_json::from_str(&line)?;
    if !response.ok {
        return Err(response.message.into());
    }
    if matches!(request.command.as_str(), "logcat" | "logcat-dump") {
        io::copy(&mut stream, &mut io::stdout().lock())?;
        std::process::exit(0);
    }
    Ok(response.message)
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
            let apps: Vec<_> = ssal::relay::allowlist::load_manager(root).into_iter().collect();
            Ok(serde_json::to_string(&apps)?)
        }
        Some("list-installed") if args.len() == 1 => {
            let apps = ssal::relay::allowlist::list_installed_packages()?;
            Ok(serde_json::to_string(&apps)?)
        }
        Some("allow") if args.len() == 2 => {
            relay_registration("grant", &args[1])?;
            let app = ssal::relay::allowlist::load_manager(root)
                .filter(|app| app.package_name == args[1])
                .ok_or("registered manager is unavailable for relay")?;
            Ok(serde_json::to_string(&app)?)
        }
        Some("revoke") if args.len() == 2 => {
            let removed = relay_registration("revoke", &args[1])? == "unregistered";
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

#[cfg(unix)]
fn relay_registration(action: &str, package: &str) -> Result<String, Box<dyn std::error::Error>> {
    if !ssal::relay::allowlist::valid_package_name(package) {
        return Err("invalid Host package name".into());
    }
    let args = ["surface-admin".into(), action.into(), package.into()];
    let cli::Action::Request(request, None) = cli::parse(&args)? else {
        unreachable!("surface-admin always sends a daemon request");
    };
    send_daemon_request(&request, None)
}

#[cfg(not(unix))]
fn main() {
    eprintln!("ssal: requires Android/Linux");
    std::process::exit(1);
}

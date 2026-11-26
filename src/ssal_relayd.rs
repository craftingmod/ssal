#[cfg(unix)]
fn main() {
    let root = std::path::PathBuf::from(ssal::unix::ROOT);
    if let Err(err) = ssal::relay::daemon::run_daemon(&root) {
        eprintln!("ssal-relayd: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("ssal-relayd requires unix");
    std::process::exit(1);
}

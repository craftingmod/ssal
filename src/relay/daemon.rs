use super::allowlist::{
    load_manager, manager_candidate, manager_is_selected, verify_manager, AppIdentity, RelayApp,
};
use super::{
    app_socket_path, camera_socket_path, control_socket_path, mic_socket_path,
    notification_socket_path,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read, Write};
#[cfg(test)]
use std::io::{BufRead, BufReader};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const MAX_CLI_ARGS: usize = 64;
const MAX_CLI_LINE_BYTES: usize = 64 * 1024;
const MAX_CLI_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_SCM_FDS: usize = 8;
const BRIDGE_BUF_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
struct CliRequest {
    #[serde(default)]
    id: Option<String>,
    args: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct CliResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    ok: bool,
    code: i32,
    stdout: String,
    stderr: String,
}

#[derive(Serialize)]
pub struct RelayStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub allowed: Vec<RelayApp>,
}

fn peer_uid(fd: RawFd) -> io::Result<u32> {
    let mut creds = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of_val(&creds) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut creds as *mut libc::ucred).cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(creds.uid)
}

fn connect_verified(socket_path: &str, expected_uid: u32) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(socket_path)?;
    let uid = peer_uid(stream.as_raw_fd())?;
    if uid != expected_uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("peer uid mismatch: expected {expected_uid}, got {uid}"),
        ));
    }
    Ok(stream)
}

fn bind_root_listener(path: &Path) -> io::Result<UnixListener> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[derive(Clone)]
struct ActiveManager {
    app: RelayApp,
    identity: AppIdentity,
    stop: Arc<AtomicBool>,
}

impl ActiveManager {
    fn connect(&self, root: &Path, socket: &str) -> Option<UnixStream> {
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        let stream = connect_verified(socket, self.app.uid).ok()?;
        (verify_manager(root, &self.identity, self.app.uid) && !self.stop.load(Ordering::Acquire))
            .then_some(stream)
    }
}

fn recv_with_fds(fd: RawFd, buf: &mut [u8]) -> io::Result<(usize, Vec<OwnedFd>)> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    let cmsg_space = unsafe { libc::CMSG_SPACE((MAX_SCM_FDS * std::mem::size_of::<RawFd>()) as u32) } as usize;
    let mut cmsg_buf = vec![0u8; cmsg_space];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = cmsg_space as _;

    let n = unsafe { libc::recvmsg(fd, &mut msg, libc::MSG_CMSG_CLOEXEC) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut fds = Vec::new();
    let mut cmsg = unsafe { libc::CMSG_FIRSTHDR(&msg) };
    while !cmsg.is_null() {
        let hdr = unsafe { &*cmsg };
        if hdr.cmsg_level == libc::SOL_SOCKET && hdr.cmsg_type == libc::SCM_RIGHTS {
            let data = unsafe { libc::CMSG_DATA(cmsg) };
            let header_len = unsafe { data.offset_from(cmsg.cast::<u8>()) } as usize;
            let count = (hdr.cmsg_len as usize).saturating_sub(header_len) / std::mem::size_of::<RawFd>();
            for i in 0..count {
                let raw = unsafe { std::ptr::read_unaligned(data.cast::<RawFd>().add(i)) };
                fds.push(unsafe { OwnedFd::from_raw_fd(raw) });
            }
        }
        cmsg = unsafe { libc::CMSG_NXTHDR(&msg, cmsg) };
    }
    Ok((n as usize, fds))
}

fn send_with_fds(fd: RawFd, data: &[u8], fds: &[OwnedFd]) -> io::Result<()> {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr() as *mut libc::c_void,
        iov_len: data.len(),
    };
    let raw_fds: Vec<RawFd> = fds.iter().map(AsRawFd::as_raw_fd).collect();
    let cmsg_space = if raw_fds.is_empty() {
        0
    } else {
        unsafe { libc::CMSG_SPACE(std::mem::size_of_val(raw_fds.as_slice()) as u32) as usize }
    };
    let mut cmsg_buf = vec![0u8; cmsg_space];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    if !raw_fds.is_empty() {
        msg.msg_control = cmsg_buf.as_mut_ptr().cast();
        msg.msg_controllen = cmsg_space as _;
        let cmsg = unsafe { libc::CMSG_FIRSTHDR(&msg) };
        unsafe {
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(raw_fds.as_slice()) as u32) as _;
            std::ptr::copy_nonoverlapping(
                raw_fds.as_ptr().cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                std::mem::size_of_val(raw_fds.as_slice()),
            );
        }
    }
    let sent = unsafe { libc::sendmsg(fd, &msg, libc::MSG_NOSIGNAL) };
    if sent < 0 {
        return Err(io::Error::last_os_error());
    }
    if sent as usize != data.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "short sendmsg on relay bridge",
        ));
    }
    Ok(())
}

// The first app-agent record may carry its graphics socket to the Host relay.
pub fn forward_app_graphics_offer(src: &UnixStream, dst: &mut UnixStream) -> io::Result<bool> {
    let Some((first, socket)) = take_app_graphics_offer(src)? else {
        return Ok(false);
    };
    send_with_fds(dst.as_raw_fd(), &[first], socket.as_slice())?;
    Ok(true)
}

const GRAPHICS_OFFER: u8 = 3;
const GRAPHICS_UNAVAILABLE: u8 = 5;

fn take_app_graphics_offer(src: &UnixStream) -> io::Result<Option<(u8, Option<OwnedFd>)>> {
    let mut first = [0u8; 1];
    let (n, mut fds) = recv_with_fds(src.as_raw_fd(), &mut first)?;
    if n == 0 {
        return Ok(None);
    }
    let graphics_socket = first[0] == GRAPHICS_OFFER && fds.len() == 1 && is_unix_seqpacket(&fds[0]);
    Ok(Some((first[0], if graphics_socket { fds.pop() } else { None })))
}

fn is_unix_seqpacket(fd: &OwnedFd) -> bool {
    let mut kind: libc::c_int = 0;
    let mut size = std::mem::size_of_val(&kind) as libc::socklen_t;
    let mut peer: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut peer_size = std::mem::size_of_val(&peer) as libc::socklen_t;
    unsafe {
        libc::getsockopt(
            fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_TYPE,
            (&mut kind as *mut libc::c_int).cast(), &mut size,
        ) == 0
            && kind == libc::SOCK_SEQPACKET
            && libc::getpeername(
                fd.as_raw_fd(), (&mut peer as *mut libc::sockaddr_storage).cast(), &mut peer_size,
            ) == 0
            && peer.ss_family as libc::c_int == libc::AF_UNIX
    }
}

fn forward_once(src: &mut UnixStream, dst: &mut UnixStream, pass_fds: bool) -> io::Result<bool> {
    let mut buf = [0u8; BRIDGE_BUF_BYTES];
    if pass_fds {
        let (n, fds) = recv_with_fds(src.as_raw_fd(), &mut buf)?;
        if n == 0 && fds.is_empty() {
            return Ok(false);
        }
        send_with_fds(dst.as_raw_fd(), &buf[..n], &fds)?;
    } else {
        let n = src.read(&mut buf)?;
        if n == 0 {
            return Ok(false);
        }
        dst.write_all(&buf[..n])?;
    }
    Ok(true)
}

pub fn bridge_streams(
    left: UnixStream,
    right: UnixStream,
    stop: &AtomicBool,
    pass_fds: bool,
) -> io::Result<()> {
    bridge_streams_inner(left, right, stop, pass_fds, false)
}

fn bridge_streams_inner(
    mut left: UnixStream,
    mut right: UnixStream,
    stop: &AtomicBool,
    pass_fds: bool,
    app_offer: bool,
) -> io::Result<()> {
    let mut guest_offer_pending = app_offer;
    let mut host_offer_pending = app_offer;
    let mut guest_graphics: Option<OwnedFd> = None;
    let mut host_graphics: Option<OwnedFd> = None;
    let mut fds = [
        libc::pollfd {
            fd: left.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: right.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: -1,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    while !stop.load(Ordering::Relaxed) {
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, 250) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(io::Error::last_os_error());
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        if rc == 0 {
            continue;
        }
        if let (Some(input), Some(output), true) = (&guest_graphics, &host_graphics, fds[2].revents != 0) {
            let mut packet = [0u8; BRIDGE_BUF_BYTES];
            let (len, handles) = recv_with_fds(input.as_raw_fd(), &mut packet)?;
            if len == 0 {
                break;
            }
            send_with_fds(output.as_raw_fd(), &packet[..len], &handles)?;
        }
        if fds[0].revents != 0 {
            if std::mem::take(&mut guest_offer_pending) {
                let Some((mut first, socket)) = take_app_graphics_offer(&left)? else { break; };
                guest_graphics = socket;
                if first == GRAPHICS_OFFER {
                    if let (Some(input), Some(_)) = (&guest_graphics, &host_graphics) {
                        fds[2].fd = input.as_raw_fd();
                    } else {
                        first = GRAPHICS_UNAVAILABLE;
                    }
                }
                right.write_all(&[first])?;
            } else if !forward_once(&mut left, &mut right, pass_fds)? {
                break;
            }
        }
        if fds[1].revents != 0 {
            if std::mem::take(&mut host_offer_pending) {
                let Some((mut first, socket)) = take_app_graphics_offer(&right)? else { break; };
                host_graphics = socket;
                if first == GRAPHICS_OFFER && host_graphics.is_none() {
                    first = GRAPHICS_UNAVAILABLE;
                }
                left.write_all(&[first])?;
            } else if !forward_once(&mut right, &mut left, pass_fds)? {
                break;
            }
        }
    }
    Ok(())
}

fn ssal_binary_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name("ssal");
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from("/data/adb/modules/ssal/bin/ssal")
}

fn truncate_utf8(bytes: &[u8]) -> String {
    let slice = &bytes[..bytes.len().min(MAX_CLI_OUTPUT_BYTES)];
    let mut text = String::from_utf8_lossy(slice).into_owned();
    if bytes.len() > MAX_CLI_OUTPUT_BYTES {
        text.push_str("\n...[truncated]");
    }
    text
}

#[cfg(test)]
pub(crate) fn execute_cli_args(ssal_bin: &Path, args: &[String]) -> CliResponse {
    execute_cli_args_with_fd(ssal_bin, args, None)
}

pub(crate) fn execute_cli_args_with_fd(
    ssal_bin: &Path,
    args: &[String],
    stdin_fd: Option<OwnedFd>,
) -> CliResponse {
    if args.is_empty() || args.len() > MAX_CLI_ARGS {
        return CliResponse {
            id: None,
            ok: false,
            code: 2,
            stdout: String::new(),
            stderr: format!("invalid argument count (expected 1..={MAX_CLI_ARGS})"),
        };
    }
    if args.iter().any(|arg| arg.contains('\0')) {
        return CliResponse {
            id: None,
            ok: false,
            code: 2,
            stdout: String::new(),
            stderr: "arguments must not contain NUL bytes".into(),
        };
    }
    let is_add_fd = args.first().map(String::as_str) == Some("add-fd")
        || (args.first().map(String::as_str) == Some("image")
            && args.get(1).map(String::as_str) == Some("add-fd"));
    if stdin_fd.is_some() && !is_add_fd {
        return CliResponse {
            id: None,
            ok: false,
            code: 2,
            stdout: String::new(),
            stderr: "file descriptor is only supported for add-fd".into(),
        };
    }
    let mut cmd = Command::new(ssal_bin);
    cmd.args(args).env(crate::ipc::APP_RELAY_ENV, "1");
    if let Some(fd) = stdin_fd {
        cmd.stdin(std::process::Stdio::from(fd));
    } else {
        cmd.stdin(std::process::Stdio::null());
    }
    match cmd.output() {
        Ok(output) => CliResponse {
            id: None,
            ok: output.status.success(),
            code: output.status.code().unwrap_or(1),
            stdout: truncate_utf8(&output.stdout),
            stderr: truncate_utf8(&output.stderr),
        },
        Err(err) => CliResponse {
            id: None,
            ok: false,
            code: 1,
            stdout: String::new(),
            stderr: format!("failed to execute {}: {err}", ssal_bin.display()),
        },
    }
}

fn dispatch_cli_line(trimmed: &str, fds: Vec<OwnedFd>, ssal_bin: &Path) -> CliResponse {
    let mut fds = fds;
    if fds.len() > 1 {
        let id = serde_json::from_str::<CliRequest>(trimmed)
            .ok()
            .and_then(|req| req.id);
        return CliResponse {
            id,
            ok: false,
            code: 2,
            stdout: String::new(),
            stderr: "expected at most one file descriptor".into(),
        };
    }
    let fd = fds.pop();
    match serde_json::from_str::<CliRequest>(trimmed) {
        Ok(req) => {
            let mut r = execute_cli_args_with_fd(ssal_bin, &req.args, fd);
            r.id = req.id;
            r
        }
        Err(err) => CliResponse {
            id: None,
            ok: false,
            code: 2,
            stdout: String::new(),
            stderr: format!("invalid JSON request: {err}"),
        },
    }
}

fn handle_cli_connection(stream: UnixStream, ssal_bin: &Path, stop: &AtomicBool) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut buf = [0u8; 4096];
    let mut pending_bytes = Vec::<u8>::new();
    let mut pending_fds = Vec::<OwnedFd>::new();
    while !stop.load(Ordering::Acquire) {
        while let Some(pos) = pending_bytes.iter().position(|&b| b == b'\n') {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let line_bytes: Vec<u8> = pending_bytes.drain(..=pos).collect();
            let line_fds: Vec<OwnedFd> = pending_fds.drain(..).collect();
            let line = String::from_utf8_lossy(&line_bytes);
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let resp = dispatch_cli_line(trimmed, line_fds, ssal_bin);
            let Ok(mut payload) = serde_json::to_vec(&resp) else {
                return;
            };
            payload.push(b'\n');
            if writer.write_all(&payload).is_err() {
                return;
            }
        }
        if pending_bytes.len() > MAX_CLI_LINE_BYTES {
            break;
        }
        match recv_with_fds(stream.as_raw_fd(), &mut buf) {
            Ok((0, _)) => break,
            Ok((n, fds)) => {
                pending_bytes.extend_from_slice(&buf[..n]);
                pending_fds.extend(fds);
                if pending_fds.len() > MAX_SCM_FDS {
                    pending_fds.truncate(MAX_SCM_FDS);
                }
            }
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock
                    || e.kind() == io::ErrorKind::TimedOut
                    || e.kind() == io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
}

fn cli_app_loop(root: PathBuf, manager: ActiveManager, ssal_bin: PathBuf) {
    let app = &manager.app;
    while !manager.stop.load(Ordering::Acquire) {
        if let Some(stream) = manager.connect(&root, &app.cli_socket) {
            eprintln!(
                "ssal_relayd_cli_connected pkg={} uid={}",
                app.package_name, app.uid
            );
            handle_cli_connection(stream, &ssal_bin, &manager.stop);
        }
        thread::sleep(Duration::from_millis(500));
    }
}

fn storage_app_loop(root: PathBuf, manager: ActiveManager) {
    let app = &manager.app;
    let storage_sock = root.join("run/storage.sock");
    while !manager.stop.load(Ordering::Acquire) {
        if let Some(app_stream) = manager.connect(&root, &app.storage_socket) {
            match UnixStream::connect(&storage_sock) {
                Ok(daemon_stream) => {
                    eprintln!(
                        "ssal_relayd_storage_connected pkg={} uid={}",
                        app.package_name, app.uid
                    );
                    if let Err(err) = bridge_streams_inner(
                        daemon_stream,
                        app_stream,
                        &manager.stop,
                        false,
                        false,
                    ) {
                        eprintln!("ssal-relayd-storage: bridge ended ({err})");
                    }
                }
                Err(_) => {
                    drop(app_stream);
                }
            }
        }
        thread::sleep(Duration::from_millis(500));
    }
}

fn spawn_stream_relay(
    name: &'static str,
    sock_path: PathBuf,
    root: PathBuf,
    selection: Arc<Mutex<Option<ActiveManager>>>,
    stop: Arc<AtomicBool>,
    select_socket: fn(&RelayApp) -> &str,
    pass_fds: bool,
) -> io::Result<thread::JoinHandle<()>> {
    let listener = bind_root_listener(&sock_path)?;
    listener.set_nonblocking(true)?;
    thread::Builder::new().name(name.into()).spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((guest_stream, _)) => {
                    if peer_uid(guest_stream.as_raw_fd()).ok() != Some(0) {
                        continue;
                    }
                    let _ = guest_stream.set_nonblocking(false);
                    let Some(manager) = selection.lock().unwrap().clone() else {
                        continue;
                    };
                    let Some(app_stream) = manager.connect(&root, select_socket(&manager.app))
                    else {
                        continue;
                    };
                    thread::spawn(move || {
                        eprintln!(
                            "{name}: bridging pkg={} uid={}",
                            manager.app.package_name, manager.app.uid
                        );
                        if let Err(err) =
                            bridge_streams_inner(
                                guest_stream, app_stream, &manager.stop, pass_fds, name == "ssal-relayd-app",
                            )
                        {
                            eprintln!("{name}: bridge ended ({err})");
                        }
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    eprintln!("{name}: accept error: {e}");
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
        let _ = fs::remove_file(&sock_path);
    })
}

fn spawn_control_loop(root: PathBuf, stop: Arc<AtomicBool>) -> io::Result<thread::JoinHandle<()>> {
    let sock_path = control_socket_path(&root);
    let listener = bind_root_listener(&sock_path)?;
    listener.set_nonblocking(true)?;
    thread::Builder::new()
        .name("ssal-relayd-ctl".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if peer_uid(stream.as_raw_fd()).ok() != Some(0) {
                            continue;
                        }
                        let _ = stream.set_nonblocking(false);
                        let mut buf = [0u8; 128];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let cmd = std::str::from_utf8(&buf[..n]).unwrap_or("").trim();
                        match cmd {
                            "status" => {
                                let status = RelayStatus {
                                    running: true,
                                    pid: Some(std::process::id()),
                                    allowed: Vec::new(),
                                };
                                if let Ok(json) = serde_json::to_vec(&status) {
                                    let _ = stream.write_all(&json);
                                }
                            }
                            "stop" => {
                                stop.store(true, Ordering::Relaxed);
                                let _ = stream.write_all(b"stopping\n");
                                break;
                            }
                            _ => {
                                let _ = stream.write_all(b"unknown command\n");
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(100));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(200)),
                }
            }
            let _ = fs::remove_file(&sock_path);
        })
}

pub fn query_status(root: &Path) -> RelayStatus {
    let allowed = load_manager(root).into_iter().collect();
    let sock = control_socket_path(root);
    if let Ok(mut stream) = UnixStream::connect(&sock) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        if stream.write_all(b"status\n").is_ok() {
            let mut buf = Vec::new();
            if stream.read_to_end(&mut buf).is_ok() {
                if let Ok(status) = serde_json::from_slice::<serde_json::Value>(&buf) {
                    return RelayStatus {
                        running: status
                            .get("running")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true),
                        pid: status.get("pid").and_then(|v| v.as_u64()).map(|p| p as u32),
                        allowed,
                    };
                }
            }
        }
    }
    RelayStatus {
        running: false,
        pid: None,
        allowed,
    }
}

pub fn stop_daemon(root: &Path) -> io::Result<String> {
    let sock = control_socket_path(root);
    let mut stream = UnixStream::connect(&sock)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(b"stop\n")?;
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    Ok(resp.trim().to_owned())
}

pub fn run_daemon(root: &Path) -> io::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let selection = Arc::new(Mutex::new(None::<ActiveManager>));
    let ssal_bin = ssal_binary_path();

    let ctl = spawn_control_loop(root.to_path_buf(), Arc::clone(&stop))?;
    let cam = spawn_stream_relay(
        "ssal-relayd-cam",
        camera_socket_path(root),
        root.to_path_buf(),
        Arc::clone(&selection),
        Arc::clone(&stop),
        |app| &app.camera_socket,
        true,
    )?;
    let mic = spawn_stream_relay(
        "ssal-relayd-mic",
        mic_socket_path(root),
        root.to_path_buf(),
        Arc::clone(&selection),
        Arc::clone(&stop),
        |app| &app.mic_socket,
        false,
    )?;
    let notif = spawn_stream_relay(
        "ssal-relayd-notif",
        notification_socket_path(root),
        root.to_path_buf(),
        Arc::clone(&selection),
        Arc::clone(&stop),
        |app| &app.notification_socket,
        false,
    )?;
    let app_relay = spawn_stream_relay(
        "ssal-relayd-app",
        app_socket_path(root),
        root.to_path_buf(),
        Arc::clone(&selection),
        Arc::clone(&stop),
        |app| &app.app_socket,
        false,
    )?;

    while !stop.load(Ordering::Relaxed) {
        let next = manager_candidate(root);
        {
            let mut current = selection.lock().unwrap();
            if current
                .as_ref()
                .map(|manager| (&manager.identity, &manager.app))
                != next.as_ref().map(|(identity, app)| (identity, app))
            {
                if let Some(manager) = current.take() {
                    manager.stop.store(true, Ordering::Release);
                }
                if let Some((identity, app)) =
                    next.filter(|(identity, _)| manager_is_selected(root, identity))
                {
                    let manager = ActiveManager {
                        identity,
                        app,
                        stop: Arc::new(AtomicBool::new(false)),
                    };
                    let worker = manager.clone();
                    let storage_worker = manager.clone();
                    let storage_root = root.to_path_buf();
                    let root = root.to_path_buf();
                    let bin = ssal_bin.clone();
                    thread::Builder::new()
                        .name("ssal-relayd-cli".into())
                        .spawn(move || cli_app_loop(root, worker, bin))?;
                    thread::Builder::new()
                        .name("ssal-relayd-storage".into())
                        .spawn(move || storage_app_loop(storage_root, storage_worker))?;
                    *current = Some(manager);
                }
            }
        }
        thread::sleep(Duration::from_millis(500));
    }

    if let Some(manager) = selection.lock().unwrap().take() {
        manager.stop.store(true, Ordering::Release);
    }
    let _ = ctl.join();
    let _ = cam.join();
    let _ = mic.join();
    let _ = notif.join();
    let _ = app_relay.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seqpacket_pair() -> [OwnedFd; 2] {
        let mut sockets = [-1; 2];
        assert_eq!(unsafe {
            libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sockets.as_mut_ptr())
        }, 0);
        sockets.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    #[test]
    fn app_graphics_offer_forwards_only_connected_seqpacket() {
        let [channel, _peer] = seqpacket_pair();
        let (pipe, _writer) = os_pipe_pair();
        for (fd, expected) in [(channel, 1), (pipe, 0)] {
            let (guest, relay_in) = UnixStream::pair().unwrap();
            let (mut relay_out, host) = UnixStream::pair().unwrap();
            send_with_fds(guest.as_raw_fd(), &[3], &[fd]).unwrap();
            assert!(forward_app_graphics_offer(&relay_in, &mut relay_out).unwrap());
            let mut first = [0];
            let (len, fds) = recv_with_fds(host.as_raw_fd(), &mut first).unwrap();
            assert_eq!((len, first, fds.len()), (1, [3], expected));
        }
    }

    #[test]
    fn app_graphics_bridge_keeps_endpoints_and_relays_frame_handles() {
        let (guest, left) = UnixStream::pair().unwrap();
        let (host, right) = UnixStream::pair().unwrap();
        let [guest_graphics, input] = seqpacket_pair();
        let [host_graphics, output] = seqpacket_pair();
        let worker = thread::spawn(move || bridge_streams_inner(left, right, &AtomicBool::new(false), false, true));

        for (sender, receiver, endpoint) in [(&host, &guest, output), (&guest, &host, input)] {
            receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            send_with_fds(sender.as_raw_fd(), &[GRAPHICS_OFFER], &[endpoint]).unwrap();
            let mut first = [0];
            let (len, handles) = recv_with_fds(receiver.as_raw_fd(), &mut first).unwrap();
            assert_eq!((len, first, handles.len()), (1, [GRAPHICS_OFFER], 0));
        }

        let (handle, _writer) = os_pipe_pair();
        send_with_fds(guest_graphics.as_raw_fd(), b"frame", &[handle]).unwrap();
        let mut ready = libc::pollfd { fd: host_graphics.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        assert_eq!(unsafe { libc::poll(&mut ready, 1, 2000) }, 1);
        let mut packet = [0; 16];
        let (len, handles) = recv_with_fds(host_graphics.as_raw_fd(), &mut packet).unwrap();
        assert_eq!((&packet[..len], handles.len()), (&b"frame"[..], 1));

        drop(guest);
        drop(host);
        worker.join().unwrap().unwrap();
    }

    #[test]
    fn bridge_forwards_bytes_and_scm_rights_fds() {
        let (guest_a, guest_b) = UnixStream::pair().unwrap();
        let (app_a, app_b) = UnixStream::pair().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);

        let handle = thread::spawn(move || bridge_streams(guest_b, app_a, &stop_clone, true));

        let (pipe_r, pipe_w) = os_pipe_pair();
        send_with_fds(guest_a.as_raw_fd(), b"HELLO", &[pipe_r]).unwrap();

        let mut buf = [0u8; 16];
        let (n, fds) = recv_with_fds(app_b.as_raw_fd(), &mut buf).unwrap();
        assert_eq!(&buf[..n], b"HELLO");
        assert_eq!(fds.len(), 1);

        let mut received = unsafe { fs::File::from(fds.into_iter().next().unwrap()) };
        let mut writer = unsafe { fs::File::from(pipe_w) };
        writer.write_all(b"ping").unwrap();
        drop(writer);
        let mut out = String::new();
        received.read_to_string(&mut out).unwrap();
        assert_eq!(out, "ping");

        stop.store(true, Ordering::Relaxed);
        drop(guest_a);
        drop(app_b);
        handle.join().unwrap().unwrap();
    }

    fn os_pipe_pair() -> (OwnedFd, OwnedFd) {
        let mut fds = [0 as RawFd; 2];
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    #[test]
    fn cli_execution_rejects_empty_and_nul_args() {
        let bin = Path::new("/nonexistent/ssal");
        let empty = execute_cli_args(bin, &[]);
        assert!(!empty.ok);
        assert_eq!(empty.code, 2);

        let nul = execute_cli_args(bin, &["bad\0arg".into()]);
        assert!(!nul.ok);
        assert_eq!(nul.code, 2);

        let (pipe_r, _pipe_w) = os_pipe_pair();
        let non_add_fd = execute_cli_args_with_fd(bin, &["status".into()], Some(pipe_r));
        assert!(!non_add_fd.ok);
        assert_eq!(non_add_fd.code, 2);
        assert!(non_add_fd.stderr.contains("add-fd"));
    }

    #[test]
    fn cli_connection_forwards_scm_rights_fd_to_add_fd() {
        let dir = std::env::temp_dir().join(format!("ssal-relay-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("mock-ssal.sh");
        fs::write(&bin, "#!/bin/sh\nexec cat\n").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let (client, server) = UnixStream::pair().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);
        let bin_clone = bin.clone();
        let handle = thread::spawn(move || handle_cli_connection(server, &bin_clone, &stop_clone));

        let (pipe_r, pipe_w) = os_pipe_pair();
        let mut writer = fs::File::from(pipe_w);
        writer.write_all(b"hello-fd").unwrap();
        drop(writer);

        let req = b"{\"id\":\"1\",\"args\":[\"image\",\"add-fd\",\"my_image\"]}\n";
        send_with_fds(client.as_raw_fd(), req, &[pipe_r]).unwrap();

        let mut reader = BufReader::new(&client);
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).unwrap();
        let resp: serde_json::Value = serde_json::from_str(&resp_line).unwrap();
        assert_eq!(resp["id"], "1");
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["stdout"], "hello-fd");

        stop.store(true, Ordering::Release);
        drop(client);
        handle.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}

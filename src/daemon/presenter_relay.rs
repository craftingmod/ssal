use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PRESENTER_ALLOW_FILE: &str = "state/presenter-allow.json";
const PRESENTER_DISPLAY_FILE: &str = "state/presenter-display.bin";
const MAX_SCM_FDS: usize = 32;
const MAX_PAYLOAD_BYTES: usize = 4096;
const TOUCH_MAGIC_LE: [u8; 4] = 0x53544348u32.to_le_bytes();
const KEY_MAGIC_LE: [u8; 4] = 0x534B4559u32.to_le_bytes();
const INPUT_HEADER_BYTES: usize = 32;
const DISPLAY_MAGIC_LE: [u8; 4] = 0x5344_4953u32.to_le_bytes();
const VSYNC_MAGIC_LE: [u8; 4] = *b"SVSY";
const PRESENTER_HEADER_BYTES: usize = 40;
const RELEASE_MAGIC: [u8; 4] = *b"SRLS";
const MAX_TOUCH_PACKET_BYTES: usize = 512;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct AllowedApp {
    pub package_name: String,
    pub uid: u32,
    pub socket_path: String,
}

#[derive(Default)]
struct AllowedApps {
    manager: Option<AllowedApp>,
    explicit: Vec<AllowedApp>,
}

impl AllowedApps {
    fn iter(&self) -> impl Iterator<Item = &AllowedApp> {
        self.manager
            .iter()
            .chain(self.explicit.iter().filter(|app| {
                self.manager
                    .as_ref()
                    .is_none_or(|manager| manager.package_name != app.package_name)
            }))
    }
}

#[derive(Clone, Default)]
pub(crate) struct RelayHandle {
    allowlist: Arc<Mutex<AllowedApps>>,
    composer_fd: Arc<Mutex<Option<Arc<OwnedFd>>>>,
    input_fd: Arc<Mutex<Option<Arc<OwnedFd>>>>,
    app_fd: Arc<Mutex<Option<Arc<OwnedFd>>>>,
    display: Arc<Mutex<Option<[u8; 20]>>>,
}

pub(crate) fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.contains('.')
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

pub(crate) fn parse_packages_list(contents: &str, package_name: &str) -> Option<AllowedApp> {
    for line in contents.lines() {
        let mut fields = line.split_whitespace();
        let Some(pkg) = fields.next() else {
            continue;
        };
        if pkg != package_name {
            continue;
        }
        let Some(uid_str) = fields.next() else {
            continue;
        };
        let Ok(uid) = uid_str.parse::<u32>() else {
            continue;
        };
        let _debuggable = fields.next();
        let data_dir = fields
            .next()
            .filter(|dir| dir.starts_with('/'))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("/data/user/0/{package_name}"));
        let socket_path = format!(
            "{}/cache/ssal-presenter.sock",
            data_dir.trim_end_matches('/')
        );
        return Some(AllowedApp {
            package_name: package_name.to_owned(),
            uid,
            socket_path,
        });
    }
    None
}

fn load_allowlist(root: &Path) -> Vec<AllowedApp> {
    let path = root.join(PRESENTER_ALLOW_FILE);
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub(crate) fn allow_package(
    root: &Path,
    package_name: &str,
    relay: &RelayHandle,
) -> io::Result<String> {
    if !valid_package_name(package_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid package name '{package_name}'"),
        ));
    }
    let packages_list = fs::read_to_string("/data/system/packages.list").map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("failed to read /data/system/packages.list: {e}"),
        )
    })?;
    let app = parse_packages_list(&packages_list, package_name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("package '{package_name}' not found in /data/system/packages.list"),
        )
    })?;

    let mut allowed = relay.allowlist.lock().unwrap();
    let mut list = allowed.explicit.clone();
    if let Some(existing) = list.iter_mut().find(|a| a.package_name == package_name) {
        *existing = app.clone();
    } else {
        list.push(app.clone());
    }
    let json = serde_json::to_vec_pretty(&list).map_err(io::Error::other)?;
    super::atomic(&root.join(PRESENTER_ALLOW_FILE), &json)?;
    allowed.explicit = list;

    Ok(format!(
        "allowed {} uid={} socket={}",
        app.package_name, app.uid, app.socket_path
    ))
}

pub(super) fn allowed_apps(relay: &RelayHandle) -> Vec<AllowedApp> {
    relay.allowlist.lock().unwrap().iter().cloned().collect()
}

pub(super) fn set_manager(relay: &RelayHandle, manager: Option<AllowedApp>) {
    let mut allowed = relay.allowlist.lock().unwrap();
    if allowed.manager != manager {
        allowed.manager = manager;
        reset_app(&mut relay.app_fd.lock().unwrap());
    }
}

fn reset_app(app: &mut Option<Arc<OwnedFd>>) {
    if let Some(fd) = app.take() {
        unsafe { libc::shutdown(fd.as_raw_fd(), libc::SHUT_RDWR) };
    }
}

fn composer_disconnected(relay: &RelayHandle, fd: &Arc<OwnedFd>) {
    let mut composer = relay.composer_fd.lock().unwrap();
    if composer
        .as_ref()
        .is_some_and(|current| Arc::ptr_eq(current, fd))
    {
        *composer = None;
        reset_app(&mut relay.app_fd.lock().unwrap());
    }
}

pub(crate) fn set_composer_fd(relay: &RelayHandle, fd: OwnedFd) {
    let fd = Arc::new(fd);
    let mut composer = relay.composer_fd.lock().unwrap();
    let mut app = relay.app_fd.lock().unwrap();
    if let Some(packet) = *relay.display.lock().unwrap() {
        if let Err(err) = send_control(&fd, &packet, &[]) {
            eprintln!("ssald_presenter_cached_display_err={err}");
        }
    }
    if let Some(previous) = composer.replace(Arc::clone(&fd)) {
        unsafe { libc::shutdown(previous.as_raw_fd(), libc::SHUT_RDWR) };
    }
    reset_app(&mut app);
}

pub(crate) fn register_input(
    relay: &RelayHandle,
    mut stream: UnixStream,
    fd: OwnedFd,
) -> io::Result<()> {
    stream.set_read_timeout(None)?;
    let fd = Arc::new(fd);
    let registration = Arc::downgrade(&fd);
    *relay.input_fd.lock().unwrap() = Some(fd);

    let result = (|| {
        ssal::unix::reply(&mut stream, true, "input fd registered")?;
        if stream.read(&mut [0])? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected input registration data",
            ));
        }
        Ok(())
    })();
    let mut input = relay.input_fd.lock().unwrap();
    if input
        .as_ref()
        .is_some_and(|fd| Arc::as_ptr(fd) == registration.as_ptr())
    {
        *input = None;
    }
    // The worker waits for EOF on this stream before unmounting Guest /dev.
    result
}

pub(crate) fn start(root: &Path) -> RelayHandle {
    let manager = ssal::relay::allowlist::load_manager(root).map(|app| AllowedApp {
        package_name: app.package_name,
        uid: app.uid,
        socket_path: format!("{}/cache/ssal-presenter.sock", app.data_dir),
    });
    let display_path = root.join(PRESENTER_DISPLAY_FILE);
    let display = fs::read(&display_path)
        .ok()
        .as_deref()
        .and_then(display_packet);
    let handle = RelayHandle {
        allowlist: Arc::new(Mutex::new(AllowedApps {
            manager,
            explicit: load_allowlist(root),
        })),
        display: Arc::new(Mutex::new(display)),
        ..RelayHandle::default()
    };
    let connector_handle = handle.clone();
    std::thread::Builder::new()
        .name("ssal-presenter-app".into())
        .spawn(move || app_connector_loop(connector_handle))
        .expect("spawn presenter app connector thread");
    let pump_handle = handle.clone();
    std::thread::Builder::new()
        .name("ssal-presenter-pump".into())
        .spawn(move || composer_pump_loop(pump_handle))
        .expect("spawn presenter composer pump thread");
    let input_handle = handle.clone();
    std::thread::Builder::new()
        .name("ssal-input-pump".into())
        .spawn(move || input_pump_loop(input_handle, display_path))
        .expect("spawn presenter input pump thread");
    handle
}

fn connect_seqpacket_path(path: &str) -> io::Result<OwnedFd> {
    let c_path = std::ffi::CString::new(path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid socket path"))?;
    let bytes = c_path.as_bytes_with_nul();
    let mut sun: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sun.sun_family = libc::AF_UNIX as _;
    if bytes.len() > sun.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socket path too long",
        ));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            sun.sun_path.as_mut_ptr().cast::<u8>(),
            bytes.len(),
        );
    }
    let addr_len = std::mem::size_of::<libc::sa_family_t>() + bytes.len();
    connect_seqpacket(&sun, addr_len)
}

fn connect_seqpacket(sun: &libc::sockaddr_un, addr_len: usize) -> io::Result<OwnedFd> {
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let rc = unsafe {
        libc::connect(
            owned.as_raw_fd(),
            (sun as *const libc::sockaddr_un).cast(),
            addr_len as libc::socklen_t,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(owned)
}

fn peer_uid(fd: &OwnedFd) -> io::Result<u32> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid as u32)
}

fn peer_closed(fd: &OwnedFd) -> bool {
    let mut pfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLHUP | libc::POLLERR,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
    rc > 0 && (pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0
}

fn app_connector_loop(relay: RelayHandle) {
    loop {
        {
            let mut guard = relay.app_fd.lock().unwrap();
            if let Some(ref fd) = *guard {
                if !peer_closed(fd) {
                    drop(guard);
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                *guard = None;
            }
        }

        let snapshot = allowed_apps(&relay);
        if snapshot.is_empty() {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }

        let mut connected = false;
        for app in snapshot {
            let Ok(new_app_fd) = connect_seqpacket_path(&app.socket_path) else {
                continue;
            };
            let Ok(uid) = peer_uid(&new_app_fd) else {
                continue;
            };
            if uid != app.uid {
                eprintln!(
                    "ssald_presenter_relay_uid_mismatch pkg={} expected={} actual={}",
                    app.package_name, app.uid, uid
                );
                continue;
            }
            let allowed = relay.allowlist.lock().unwrap();
            if !allowed.iter().any(|current| current == &app) {
                continue;
            }
            let composer = relay.composer_fd.lock().unwrap();
            if let Some(ref vc_fd) = *composer {
                if send_control(vc_fd, b"V", &[]).is_err() {
                    continue;
                }
            }
            *relay.app_fd.lock().unwrap() = Some(Arc::new(new_app_fd));
            eprintln!(
                "ssald_presenter_relay_app_connected pkg={} uid={}",
                app.package_name, app.uid
            );
            connected = true;
            break;
        }

        if !connected {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

fn send_packet(sock_fd: RawFd, data: &[u8], fds: &[RawFd]) -> io::Result<()> {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr() as *mut libc::c_void,
        iov_len: data.len(),
    };
    let cmsg_space = if fds.is_empty() {
        0
    } else {
        unsafe { libc::CMSG_SPACE(std::mem::size_of_val(fds) as u32) as usize }
    };
    let mut cmsg_buf = vec![0u8; cmsg_space];

    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    if !fds.is_empty() {
        msg.msg_control = cmsg_buf.as_mut_ptr().cast();
        msg.msg_controllen = cmsg_space as _;
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as u32) as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr().cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                std::mem::size_of_val(fds),
            );
        }
    }

    let sent = unsafe { libc::sendmsg(sock_fd, &msg, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) };
    if sent < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn send_control(fd: &OwnedFd, packet: &[u8], fds: &[RawFd]) -> io::Result<()> {
    loop {
        match send_packet(fd.as_raw_fd(), packet, fds) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                let mut pfd = libc::pollfd {
                    fd: fd.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                };
                let result = unsafe { libc::poll(&mut pfd, 1, 250) };
                if result > 0 && pfd.revents & libc::POLLOUT != 0 {
                    continue;
                }
                return Err(err);
            }
            result => return result,
        }
    }
}

fn dropped_release(frame: &[u8]) -> Option<[u8; 16]> {
    if frame.len() < 48
        || frame[..4] != 0x5353_414cu32.to_le_bytes()
        || frame[4..8] != 2u32.to_le_bytes()
    {
        return None;
    }
    let mut release = [0; 16];
    release[..4].copy_from_slice(&RELEASE_MAGIC);
    release[4..8].copy_from_slice(&frame[8..12]);
    release[8..].copy_from_slice(&frame[40..48]);
    Some(release)
}

fn received_rights(msg: &libc::msghdr) -> Vec<OwnedFd> {
    let mut fds = Vec::new();
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let data = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                for i in 0..len / size_of::<RawFd>() {
                    fds.push(OwnedFd::from_raw_fd(data.add(i).read_unaligned()));
                }
            }
            cmsg = libc::CMSG_NXTHDR(msg, cmsg);
        }
    }
    fds
}

fn composer_pump_loop(relay: RelayHandle) {
    let mut payload = vec![0u8; MAX_PAYLOAD_BYTES];
    let cmsg_cap =
        unsafe { libc::CMSG_SPACE((MAX_SCM_FDS * std::mem::size_of::<RawFd>()) as u32) as usize };
    let mut cmsg_buf = vec![0u8; cmsg_cap];

    loop {
        let Some(vc_fd) = relay.composer_fd.lock().unwrap().clone() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };

        loop {
            let mut pfd = libc::pollfd {
                fd: vc_fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let prc = unsafe { libc::poll(&mut pfd, 1, 200) };
            if prc < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break;
            }
            if prc == 0 {
                let replaced = relay
                    .composer_fd
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|cur| !Arc::ptr_eq(cur, &vc_fd));
                if replaced {
                    break;
                }
                continue;
            }
            if (pfd.revents & libc::POLLIN) == 0 {
                if (pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
                    composer_disconnected(&relay, &vc_fd);
                    eprintln!("ssald_presenter_relay_composer_disconnected");
                    break;
                }
                continue;
            }

            let mut iov = libc::iovec {
                iov_base: payload.as_mut_ptr().cast(),
                iov_len: payload.len(),
            };
            let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg_buf.as_mut_ptr().cast();
            msg.msg_controllen = cmsg_buf.len() as _;

            let n = unsafe { libc::recvmsg(vc_fd.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
            let received_fds = if n >= 0 {
                received_rights(&msg)
            } else {
                Vec::new()
            };
            if n <= 0 {
                composer_disconnected(&relay, &vc_fd);
                eprintln!("ssald_presenter_relay_composer_disconnected");
                break;
            }

            if (msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC)) != 0 {
                continue;
            }

            let raw_fds: Vec<RawFd> = received_fds.iter().map(AsRawFd::as_raw_fd).collect();
            let composer = relay.composer_fd.lock().unwrap();
            if composer
                .as_ref()
                .is_none_or(|current| !Arc::ptr_eq(current, &vc_fd))
            {
                break;
            }
            let app = relay.app_fd.lock().unwrap().clone();
            let frame = &payload[..n as usize];
            let delivered = app.as_ref().is_some_and(|app| {
                if frame == b"Q" {
                    return send_control(app, frame, &[]).is_ok();
                }
                match send_packet(app.as_raw_fd(), frame, &raw_fds) {
                    Ok(()) => true,
                    Err(err) => {
                        // Reconnect if the viewer missed a slot registration.
                        let registers = frame
                            .get(..PRESENTER_HEADER_BYTES)
                            .is_some_and(|header| header[28..36].iter().any(|&byte| byte != 0));
                        if registers || err.kind() != io::ErrorKind::WouldBlock {
                            let mut guard = relay.app_fd.lock().unwrap();
                            if guard
                                .as_ref()
                                .is_some_and(|current| Arc::ptr_eq(current, app))
                            {
                                reset_app(&mut guard);
                            }
                            eprintln!("ssald_presenter_relay_app_disconnected: {err}");
                        }
                        false
                    }
                }
            });
            drop(composer);
            if !delivered {
                if let Some(release) = dropped_release(frame) {
                    if let Err(err) = send_control(&vc_fd, &release, &[]) {
                        eprintln!("ssald_presenter_drop_ack_err={err}");
                    }
                }
            }
            drop(received_fds);
        }
    }
}

fn valid_input_packet(packet: &[u8]) -> bool {
    packet.len() >= INPUT_HEADER_BYTES
        && (packet[..4] == TOUCH_MAGIC_LE
            || (packet.len() == INPUT_HEADER_BYTES && packet[..4] == KEY_MAGIC_LE))
}

fn display_packet(packet: &[u8]) -> Option<[u8; 20]> {
    let packet: [u8; 20] = packet.try_into().ok()?;
    let [version, width, height, refresh] = [4, 8, 12, 16]
        .map(|offset| u32::from_le_bytes(packet[offset..offset + 4].try_into().unwrap()));
    (packet.starts_with(&DISPLAY_MAGIC_LE)
        && version == 1
        && (1..=4096).contains(&width)
        && (1..=4096).contains(&height)
        && (30_000..=240_000).contains(&refresh))
        .then_some(packet)
}

fn input_pump_loop(relay: RelayHandle, display_path: PathBuf) {
    let mut buf = [0u8; MAX_TOUCH_PACKET_BYTES];
    let mut saved_display = *relay.display.lock().unwrap();

    loop {
        let Some(app_fd) = relay.app_fd.lock().unwrap().clone() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };

        loop {
            let mut pfd = libc::pollfd {
                fd: app_fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let prc = unsafe { libc::poll(&mut pfd, 1, 200) };
            if prc < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break;
            }
            if prc == 0 {
                let replaced = relay
                    .app_fd
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|cur| !Arc::ptr_eq(cur, &app_fd));
                if replaced {
                    break;
                }
                continue;
            }
            if (pfd.revents & libc::POLLIN) == 0 {
                if (pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
                    let mut guard = relay.app_fd.lock().unwrap();
                    if guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &app_fd)) {
                        *guard = None;
                    }
                    eprintln!("ssald_presenter_relay_app_disconnected");
                    break;
                }
                continue;
            }

            let mut iov = libc::iovec {
                iov_base: buf.as_mut_ptr().cast(),
                iov_len: buf.len(),
            };
            let mut cmsg = [0usize; 8];
            let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg.as_mut_ptr().cast();
            msg.msg_controllen = std::mem::size_of_val(&cmsg) as _;
            let n = unsafe {
                libc::recvmsg(
                    app_fd.as_raw_fd(),
                    &mut msg,
                    libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EIO);
                if err == libc::EAGAIN || err == libc::EWOULDBLOCK || err == libc::EINTR {
                    continue;
                }
                let mut guard = relay.app_fd.lock().unwrap();
                if guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &app_fd)) {
                    *guard = None;
                }
                eprintln!("ssald_presenter_relay_app_disconnected");
                break;
            }
            let fds = received_rights(&msg);
            if n == 0 {
                let mut guard = relay.app_fd.lock().unwrap();
                if guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &app_fd)) {
                    *guard = None;
                }
                eprintln!("ssald_presenter_relay_app_disconnected");
                break;
            }

            if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
                continue;
            }
            let len = n as usize;
            let packet = &buf[..len];
            let display = fds.is_empty().then(|| display_packet(packet)).flatten();
            let release = len == 16 && packet.starts_with(&RELEASE_MAGIC) && fds.len() <= 1;
            let control = fds.is_empty()
                && (packet == b"Q"
                    || packet == b"R"
                    || packet == b"F"
                    || display.is_some()
                    || (len == 16 && packet.starts_with(&VSYNC_MAGIC_LE)));
            if release || control {
                let composer = {
                    let composer = relay.composer_fd.lock().unwrap();
                    let app = relay.app_fd.lock().unwrap();
                    if app
                        .as_ref()
                        .is_none_or(|current| !Arc::ptr_eq(current, &app_fd))
                    {
                        break;
                    }
                    if let Some(display) = display {
                        *relay.display.lock().unwrap() = Some(display);
                    }
                    composer.clone()
                };
                if let Some(vc_fd) = composer {
                    let raw_fds: Vec<_> = fds.iter().map(AsRawFd::as_raw_fd).collect();
                    if let Err(err) = send_control(&vc_fd, packet, &raw_fds) {
                        eprintln!("ssald_presenter_control_err={err}");
                    }
                }
                if let Some(display) = display.filter(|display| Some(*display) != saved_display) {
                    match super::atomic(&display_path, &display) {
                        Ok(()) => saved_display = Some(display),
                        Err(err) => eprintln!("ssald_presenter_save_display_err={err}"),
                    }
                }
                continue;
            }
            if !fds.is_empty() || !valid_input_packet(packet) {
                continue;
            }

            let mut input_fd = relay.input_fd.lock().unwrap();
            if let Some(in_fd) = input_fd.as_ref() {
                let sent = unsafe {
                    libc::send(
                        in_fd.as_raw_fd(),
                        buf.as_ptr().cast(),
                        len,
                        libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
                    )
                };
                if sent < 0 {
                    let err = io::Error::last_os_error()
                        .raw_os_error()
                        .unwrap_or(libc::EIO);
                    if err != libc::EAGAIN && err != libc::EWOULDBLOCK {
                        *input_fd = None;
                        eprintln!("ssald_presenter_relay_input_disconnected");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_registration_releases_fd_before_control_eof() -> io::Result<()> {
        use std::io::BufRead;
        use std::net::Shutdown;

        let relay = RelayHandle {
            allowlist: Default::default(),
            composer_fd: Default::default(),
            input_fd: Default::default(),
            app_fd: Default::default(),
            display: Default::default(),
        };
        let (control, server) = UnixStream::pair()?;
        let (mut injector, fd) = UnixStream::pair()?;
        let timeout = Some(Duration::from_secs(2));
        control.set_read_timeout(timeout)?;
        injector.set_read_timeout(timeout)?;
        let handle = relay.clone();
        let worker = std::thread::spawn(move || register_input(&handle, server, fd.into()));
        let mut control = io::BufReader::new(control);
        let mut response = String::new();
        control.read_line(&mut response)?;
        assert!(serde_json::from_str::<ssal::unix::Response>(&response)?.ok);
        assert!(relay.input_fd.lock().unwrap().is_some());

        control.get_ref().shutdown(Shutdown::Write)?;
        assert_eq!(control.read(&mut [0])?, 0);
        assert_eq!(injector.read(&mut [0])?, 0);
        assert!(relay.input_fd.lock().unwrap().is_none());
        worker.join().unwrap()
    }

    #[test]
    fn accepts_key_and_touch_packets() {
        let mut packet = [0u8; INPUT_HEADER_BYTES + 16];
        packet[..4].copy_from_slice(&KEY_MAGIC_LE);
        assert!(valid_input_packet(&packet[..INPUT_HEADER_BYTES]));
        assert!(!valid_input_packet(&packet[..INPUT_HEADER_BYTES - 1]));
        assert!(!valid_input_packet(&packet));
        packet[..4].copy_from_slice(&TOUCH_MAGIC_LE);
        assert!(valid_input_packet(&packet));
        packet[..4].fill(0);
        assert!(!valid_input_packet(&packet[..INPUT_HEADER_BYTES]));
    }

    #[test]
    fn caches_only_valid_display_packets() {
        let packet: [u8; 20] = [0x5344_4953u32, 1, 1440, 3120, 119_880]
            .map(u32::to_le_bytes)
            .concat()
            .try_into()
            .unwrap();
        assert_eq!(display_packet(&packet), Some(packet));
        assert_eq!(display_packet(&packet[..19]), None);
        for offset in [0, 4, 8, 12, 16] {
            let mut invalid = packet;
            invalid[offset..offset + 4].fill(0);
            assert_eq!(display_packet(&invalid), None);
        }
    }

    #[test]
    fn validates_package_names() {
        assert!(valid_package_name("alyac.android.ssal"));
        assert!(valid_package_name("com.example.app_1"));
        assert!(!valid_package_name("singleword"));
        assert!(!valid_package_name(".leading.dot"));
        assert!(!valid_package_name("trailing.dot."));
        assert!(!valid_package_name("a..b"));
        assert!(!valid_package_name("a/b.c"));
    }

    #[test]
    fn manager_takes_priority_over_old_explicit_entry() {
        let mut allowed = AllowedApps::default();
        let old = parse_packages_list(
            "alyac.android.ssal 10058 1 /data/user/0/alyac.android.ssal",
            "alyac.android.ssal",
        )
        .unwrap();
        let manager = AllowedApp {
            uid: 10059,
            ..old.clone()
        };
        allowed.explicit.push(old.clone());
        allowed.manager = Some(manager.clone());
        assert_eq!(allowed.iter().collect::<Vec<_>>(), vec![&manager]);
        allowed.manager = None;
        assert_eq!(allowed.iter().collect::<Vec<_>>(), vec![&old]);
    }

    #[test]
    fn parses_packages_list_entry() {
        let sample = "\
com.android.shell 2000 0 /data/user/0/com.android.shell platform:privapp 0 0 1
alyac.android.ssal 10059 1 /data/user/0/alyac.android.ssal default:targetSdkVersion=37 0 0 1
";
        let app = parse_packages_list(sample, "alyac.android.ssal").unwrap();
        assert_eq!(app.uid, 10059);
        assert_eq!(
            app.socket_path,
            "/data/user/0/alyac.android.ssal/cache/ssal-presenter.sock"
        );
        assert!(parse_packages_list(sample, "com.missing.app").is_none());
    }
}

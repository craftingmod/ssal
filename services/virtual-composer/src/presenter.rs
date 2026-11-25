use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::{SyncSender, TrySendError},
    Arc, Condvar, Mutex,
};

use crate::release;

const PACKET_MAGIC: u32 = 0x5353_414C; // 'SSAL'
const PACKET_VERSION: u32 = 1;
const DEFAULT_SOCKET: &str = "@ssal-virtual-composer-presenter";
const MAX_SCM_FDS: usize = 32;
const DISPLAY_MAGIC: u32 = 0x5344_4953; // 'SDIS'
const VSYNC_MAGIC: [u8; 4] = *b"SVSY";
pub const VSYNC_ANCHOR_TTL_NS: i64 = 2_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayMode {
    pub width: i32,
    pub height: i32,
    pub period_ns: i32,
}

impl Default for DisplayMode {
    fn default() -> Self {
        Self {
            width: 1080,
            height: 1920,
            period_ns: 16_666_667,
        }
    }
}

struct DisplayModes {
    config_id: i32,
    active: DisplayMode,
    anchor_ns: Option<i64>,
    listeners: Vec<SyncSender<()>>,
}

impl DisplayModes {
    fn update(&mut self, mode: DisplayMode) {
        if self.active == mode {
            return;
        }
        self.config_id += 1;
        self.active = mode;
        self.anchor_ns = None;
        self.listeners
            .retain(|listener| listener.try_send(()) != Err(TrySendError::Disconnected(())));
    }

    fn accept_anchor(&mut self, period_ns: i32, anchor_ns: i64) {
        // Let the scheduled tick finish before the timer reads the new anchor.
        if self.active.period_ns == period_ns && Some(anchor_ns) > self.anchor_ns {
            self.anchor_ns = Some(anchor_ns);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PresenterPacketHeader {
    magic: u32,
    version: u32,
    slot: i32,
    width: u32,
    height: u32,
    format: u32,
    dataspace: i32,
    num_fds: u32,
    num_ints: u32,
    has_fence: u32,
}

struct CachedHandle {
    fds: Vec<OwnedFd>,
    ints: Vec<i32>,
    width: u32,
    height: u32,
    sent_generation: u64,
}

struct PeerState {
    fd: Option<OwnedFd>,
    generation: u64,
    mode: Mode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Waiting,
    Legacy,
    Fenced,
    Disabled,
}

struct LastFrame {
    slot: i32,
    format: u32,
    dataspace: i32,
    acquire_fence: Option<OwnedFd>,
    release_fence: Option<OwnedFd>,
}

pub struct PresenterBridge {
    peer: Arc<Mutex<PeerState>>,
    generation: Arc<AtomicU64>,
    slots: Arc<Mutex<BTreeMap<i32, CachedHandle>>>,
    last_frame: Arc<Mutex<Option<LastFrame>>>,
    display_modes: Arc<Mutex<DisplayModes>>,
    releases: Arc<Mutex<Option<release::Tracker>>>,
}

pub fn dup_fd(raw: RawFd) -> Option<OwnedFd> {
    if raw < 0 {
        return None;
    }
    let fd = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, 0) };
    if fd < 0 {
        None
    } else {
        Some(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

impl PresenterBridge {
    pub fn start_from_env() -> Self {
        let peer = Arc::new(Mutex::new(PeerState {
            fd: None,
            generation: 0,
            mode: Mode::Waiting,
        }));
        let generation = Arc::new(AtomicU64::new(0));
        let slots = Arc::new(Mutex::new(BTreeMap::new()));
        let last_frame = Arc::new(Mutex::new(None));
        let display_modes = Arc::new(Mutex::new(DisplayModes {
            config_id: 0,
            active: DisplayMode::default(),
            anchor_ns: None,
            listeners: Vec::new(),
        }));
        let releases = Arc::new(Mutex::new(None));

        if let Ok(fd_str) = std::env::var("SSAL_PRESENTER_FD") {
            if let Ok(raw_fd) = fd_str.trim().parse::<RawFd>() {
                if let Some(owned) = dup_fd(raw_fd) {
                    if raw_fd == 0 {
                        let dev_null = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
                        if dev_null >= 0 {
                            unsafe {
                                libc::dup2(dev_null, 0);
                                if dev_null > 2 {
                                    libc::close(dev_null);
                                }
                            }
                        }
                    }
                    let rx_fd = dup_fd(owned.as_raw_fd());
                    if let Some(mode) = initial_display_mode(&owned) {
                        display_modes.lock().unwrap().active = mode;
                    }
                    let init_gen = generation.fetch_add(1, Ordering::AcqRel) + 1;
                    {
                        let mut guard = peer.lock().unwrap();
                        guard.fd = Some(owned);
                        guard.generation = init_gen;
                    }
                    println!("virtual_composer_presenter_fd_ready fd={raw_fd} gen={init_gen}");
                    if let Some(rx_fd) = rx_fd {
                        let peer_clone = Arc::clone(&peer);
                        let gen_clone = Arc::clone(&generation);
                        let slots_clone = Arc::clone(&slots);
                        let last_clone = Arc::clone(&last_frame);
                        let modes = Arc::clone(&display_modes);
                        let release_clone = Arc::clone(&releases);
                        std::thread::spawn(move || {
                            control_loop(
                                rx_fd,
                                peer_clone,
                                gen_clone,
                                slots_clone,
                                last_clone,
                                modes,
                                release_clone,
                            )
                        });
                    }
                    return Self {
                        peer,
                        generation,
                        slots,
                        last_frame,
                        display_modes,
                        releases,
                    };
                }
            }
        }

        let addr = std::env::var("SSAL_PRESENTER_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into());
        if !addr.is_empty() && addr != "none" {
            let peer_clone = Arc::clone(&peer);
            let gen_clone = Arc::clone(&generation);
            std::thread::spawn(move || accept_loop(&addr, peer_clone, gen_clone));
        }

        Self {
            peer,
            generation,
            slots,
            last_frame,
            display_modes,
            releases,
        }
    }

    pub fn display_config(&self) -> (i32, DisplayMode) {
        let modes = self.display_modes.lock().unwrap();
        (modes.config_id, modes.active)
    }

    pub fn vsync_timing(&self) -> (i32, DisplayMode, Option<i64>) {
        let modes = self.display_modes.lock().unwrap();
        (modes.config_id, modes.active, modes.anchor_ns)
    }

    pub fn subscribe_display_changes(&self, sender: SyncSender<()>) {
        self.display_modes.lock().unwrap().listeners.push(sender);
    }

    pub fn cache_handle(&self, slot: i32, fds: Vec<OwnedFd>, ints: Vec<i32>, mode: DisplayMode) {
        let mut last_frame = self.last_frame.lock().unwrap();
        if last_frame.as_ref().is_some_and(|frame| frame.slot == slot) {
            *last_frame = None;
        }
        self.slots.lock().unwrap().insert(
            slot,
            CachedHandle {
                fds,
                ints,
                width: mode.width as u32,
                height: mode.height as u32,
                sent_generation: 0,
            },
        );
    }

    pub fn retire_previous(&self, current_slot: Option<i32>) -> Option<OwnedFd> {
        let mut last = self.last_frame.lock().unwrap();
        if last
            .as_ref()
            .is_some_and(|previous| Some(previous.slot) != current_slot)
        {
            return last.take().and_then(|previous| previous.release_fence);
        }
        None
    }

    pub fn present_slot(
        &self,
        slot: i32,
        format: u32,
        dataspace: i32,
        acquire_fence: Option<OwnedFd>,
    ) -> bool {
        let mut last = self.last_frame.lock().unwrap();
        if last
            .as_ref()
            .is_some_and(|frame| frame.release_fence.is_some())
        {
            return false;
        }
        let mut frame = LastFrame {
            slot,
            format,
            dataspace,
            acquire_fence,
            release_fence: None,
        };
        let (presented, release) =
            present_slot_inner(&self.peer, &self.slots, &self.releases, &frame);
        frame.release_fence = release;
        *last = Some(frame);
        presented
    }
}

fn present_slot_inner(
    peer: &Mutex<PeerState>,
    slots: &Mutex<BTreeMap<i32, CachedHandle>>,

    releases: &Mutex<Option<release::Tracker>>,
    frame: &LastFrame,
) -> (bool, Option<OwnedFd>) {
    let LastFrame {
        slot,
        format,
        dataspace,
        ..
    } = *frame;
    let acquire_fence = frame.acquire_fence.as_ref();
    let mut peer_guard = peer.lock().unwrap();
    let Some(peer_fd) = peer_guard.fd.as_ref() else {
        return (false, None);
    };
    let peer_gen = peer_guard.generation;
    let fenced = match peer_guard.mode {
        Mode::Fenced => true,
        Mode::Legacy => false,
        Mode::Waiting | Mode::Disabled => return (false, None),
    };

    let mut slots = slots.lock().unwrap();
    let Some(cached) = slots.get_mut(&slot) else {
        eprintln!("virtual_composer_presenter_missing_slot slot={slot}");
        return (false, None);
    };

    let send_handle = cached.sent_generation != peer_gen;
    let num_fds = if send_handle { cached.fds.len() } else { 0 };
    let num_ints = if send_handle { cached.ints.len() } else { 0 };
    let has_fence = if acquire_fence.is_some() { 1 } else { 0 };

    if num_fds + has_fence > MAX_SCM_FDS {
        eprintln!(
            "virtual_composer_presenter_drop slot={slot} too_many_fds={}",
            num_fds + has_fence
        );
        return (false, None);
    }

    let reserved = if fenced {
        match releases
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .reserve(slot, acquire_fence)
        {
            Ok(pair) => Some(pair),
            Err(err) => {
                eprintln!("virtual_composer_proxy_fence_err={err}");
                return (false, None);
            }
        }
    } else {
        None
    };
    let seq = reserved.as_ref().map_or(0, |(seq, _)| *seq);
    let header = PresenterPacketHeader {
        magic: PACKET_MAGIC,
        version: if fenced { 2 } else { PACKET_VERSION },
        slot,
        width: cached.width,
        height: cached.height,
        format,
        dataspace,
        num_fds: num_fds as u32,
        num_ints: num_ints as u32,
        has_fence: has_fence as u32,
    };

    let mut fds_to_send: Vec<RawFd> = Vec::with_capacity(num_fds + has_fence);
    if send_handle {
        for fd in &cached.fds {
            fds_to_send.push(fd.as_raw_fd());
        }
    }
    if let Some(fence) = acquire_fence {
        fds_to_send.push(fence.as_raw_fd());
    }

    let ints_slice: &[i32] = if send_handle { &cached.ints } else { &[] };
    match send_packet(peer_fd.as_raw_fd(), &header, seq, ints_slice, &fds_to_send) {
        Ok(send_ns) => {
            if let Some(send_ns) = send_ns {
                eprintln!("SsalFrameLatency: guestFrame {seq} {send_ns}");
            }
            if send_handle {
                cached.sent_generation = peer_gen;
            }
            (true, reserved.map(|(_, fence)| fence))
        }
        Err(err) => {
            if err == libc::EPIPE || err == libc::ECONNRESET || err == libc::ENOTCONN {
                eprintln!("virtual_composer_presenter_disconnected errno={err}");
                peer_guard.fd = None;
            } else if err != libc::EAGAIN && err != libc::EWOULDBLOCK {
                eprintln!("virtual_composer_presenter_send_err errno={err}");
            }
            if seq != 0 {
                let _ = releases
                    .lock()
                    .unwrap()
                    .as_mut()
                    .unwrap()
                    .complete(seq, slot);
            }
            (false, None)
        }
    }
}

fn send_packet(
    sock_fd: RawFd,
    header: &PresenterPacketHeader,
    seq: u64,
    ints: &[i32],
    fds: &[RawFd],
) -> Result<Option<i64>, i32> {
    let seq_bytes = seq.to_le_bytes();
    let mut iov = [
        libc::iovec {
            iov_base: (header as *const PresenterPacketHeader) as *mut libc::c_void,
            iov_len: std::mem::size_of::<PresenterPacketHeader>(),
        },
        libc::iovec {
            iov_base: seq_bytes.as_ptr() as *mut libc::c_void,
            iov_len: if seq == 0 { 0 } else { seq_bytes.len() },
        },
        libc::iovec {
            iov_base: ints.as_ptr() as *mut libc::c_void,
            iov_len: std::mem::size_of_val(ints),
        },
    ];
    let iovlen = if ints.is_empty() { 2 } else { 3 };

    let cmsg_space = if fds.is_empty() {
        0
    } else {
        unsafe { libc::CMSG_SPACE(std::mem::size_of_val(fds) as u32) as usize }
    };
    let mut cmsg_buf = vec![0u8; cmsg_space];

    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_mut_ptr();
    msg.msg_iovlen = iovlen;
    if !fds.is_empty() {
        msg.msg_control = cmsg_buf.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = cmsg_space as _;
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as u32) as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr() as *const u8,
                libc::CMSG_DATA(cmsg),
                std::mem::size_of_val(fds),
            );
        }
    }

    let send_ns = (seq != 0 && trace_frames()).then(crate::monotonic_ns);
    let sent = unsafe { libc::sendmsg(sock_fd, &msg, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) };
    if sent < 0 {
        Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO))
    } else {
        Ok(send_ns)
    }
}

fn trace_frames() -> bool {
    #[cfg(target_os = "android")]
    {
        let mut value = [0u8; libc::PROP_VALUE_MAX as usize];
        let len = unsafe {
            libc::__system_property_get(c"log.tag.SsalFrameLatency".as_ptr(), value.as_mut_ptr().cast())
        };
        len == 5 && value[..5] == *b"DEBUG"
    }
    #[cfg(not(target_os = "android"))]
    false
}

fn bind_unix_seqpacket(addr: &str) -> Option<OwnedFd> {
    let sock_fd =
        unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
    if sock_fd < 0 {
        eprintln!(
            "virtual_composer_presenter_socket_err={}",
            std::io::Error::last_os_error()
        );
        return None;
    }
    let listener = unsafe { OwnedFd::from_raw_fd(sock_fd) };

    let mut sun: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sun.sun_family = libc::AF_UNIX as _;
    let max_len = sun.sun_path.len();

    let addr_len = if let Some(abstract_name) = addr.strip_prefix('@') {
        let bytes = abstract_name.as_bytes();
        if bytes.len() + 1 > max_len {
            eprintln!("virtual_composer_presenter_addr_too_long={addr}");
            return None;
        }
        sun.sun_path[0] = 0;
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                sun.sun_path.as_mut_ptr().add(1) as *mut u8,
                bytes.len(),
            );
        }
        std::mem::size_of::<libc::sa_family_t>() + 1 + bytes.len()
    } else {
        let Ok(c_path) = CString::new(addr) else {
            return None;
        };
        let bytes = c_path.as_bytes_with_nul();
        if bytes.len() > max_len {
            eprintln!("virtual_composer_presenter_addr_too_long={addr}");
            return None;
        }
        unsafe {
            let _ = libc::unlink(c_path.as_ptr());
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                sun.sun_path.as_mut_ptr() as *mut u8,
                bytes.len(),
            );
        }
        std::mem::size_of::<libc::sa_family_t>() + bytes.len()
    };

    let rc = unsafe {
        libc::bind(
            listener.as_raw_fd(),
            (&sun as *const libc::sockaddr_un) as *const libc::sockaddr,
            addr_len as libc::socklen_t,
        )
    };
    if rc < 0 {
        eprintln!(
            "virtual_composer_presenter_bind_err addr={addr} err={}",
            std::io::Error::last_os_error()
        );
        return None;
    }

    if !addr.starts_with('@') {
        if let Ok(c_path) = CString::new(addr) {
            unsafe {
                libc::chmod(c_path.as_ptr(), 0o666);
            }
        }
    }

    if unsafe { libc::listen(listener.as_raw_fd(), 4) } < 0 {
        eprintln!(
            "virtual_composer_presenter_listen_err err={}",
            std::io::Error::last_os_error()
        );
        return None;
    }

    println!("virtual_composer_presenter_listening={addr}");
    Some(listener)
}

fn accept_loop(addr: &str, peer: Arc<Mutex<PeerState>>, generation: Arc<AtomicU64>) {
    let Some(listener) = bind_unix_seqpacket(addr) else {
        return;
    };
    loop {
        let client_fd = unsafe {
            libc::accept4(
                listener.as_raw_fd(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_CLOEXEC,
            )
        };
        if client_fd < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }
        let owned = unsafe { OwnedFd::from_raw_fd(client_fd) };
        let new_gen = generation.fetch_add(1, Ordering::AcqRel) + 1;
        let mut guard = peer.lock().unwrap();
        guard.fd = Some(owned);
        guard.generation = new_gen;
        guard.mode = Mode::Legacy;
        println!("virtual_composer_presenter_connected gen={new_gen}");
    }
}

fn control_loop(
    rx_fd: OwnedFd,
    peer: Arc<Mutex<PeerState>>,
    generation: Arc<AtomicU64>,
    slots: Arc<Mutex<BTreeMap<i32, CachedHandle>>>,
    last_frame: Arc<Mutex<Option<LastFrame>>>,
    display_modes: Arc<Mutex<DisplayModes>>,
    releases: Arc<Mutex<Option<release::Tracker>>>,
) {
    let mut waiting: BTreeMap<(u64, i32), OwnedFd> = BTreeMap::new();
    let mut buf = [0u8; 64];
    let mut last_refresh_mhz: Option<u32> = None;
    let refresh_rate_sync = RefreshRateSync::spawn();
    loop {
        let mut events = vec![libc::pollfd {
            fd: rx_fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        events.extend(waiting.values().map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }));
        if unsafe { libc::poll(events.as_mut_ptr(), events.len() as _, -1) } < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }
        let ready: Vec<_> = waiting
            .keys()
            .copied()
            .zip(&events[1..])
            .filter_map(|(key, event)| (event.revents != 0).then_some(key))
            .collect();
        for ((seq, slot), fd) in ready
            .into_iter()
            .filter_map(|key| waiting.remove(&key).map(|fd| (key, fd)))
        {
            if release::fence_status(&fd).ok() == Some(1) {
                finish_release(&releases, seq, slot);
            } else {
                eprintln!("virtual_composer_release_fence_error slot={slot} seq={seq}");
            }
        }
        if events[0].revents & libc::POLLIN == 0 {
            if events[0].revents != 0 {
                break;
            }
            continue;
        }
        let (n, mut fds) = match release::recv(rx_fd.as_raw_fd(), &mut buf) {
            Ok(Some(packet)) => packet,
            Ok(None) => continue,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        let packet = &buf[..n];
        if let Some((seq, slot)) = release::packet_id(packet) {
            if fds.len() > 1 || waiting.contains_key(&(seq, slot)) {
                continue;
            }
            let Some(acquire) = releases
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|tracker| tracker.acquire_for(seq, slot))
            else {
                continue;
            };
            if let Some(fence) = fds.pop().or(acquire) {
                if release::fence_status(&fence).is_ok() {
                    waiting.insert((seq, slot), fence);
                }
            } else {
                finish_release(&releases, seq, slot);
            }
            continue;
        }
        if !fds.is_empty() {
            continue;
        }
        if let Some((mode, refresh_mhz)) = parse_display_info(packet) {
            display_modes.lock().unwrap().update(mode);
            if last_refresh_mhz != Some(refresh_mhz) {
                last_refresh_mhz = Some(refresh_mhz);
                refresh_rate_sync.set(refresh_mhz);
            }
            continue;
        }
        if let Some((period_ns, anchor_ns)) = parse_vsync_anchor(packet, crate::monotonic_ns()) {
            display_modes.lock().unwrap().accept_anchor(period_ns, anchor_ns);
            continue;
        }
        if matches!(packet, b"V" | b"Q") {
            display_modes.lock().unwrap().anchor_ns = None;
        }
        if packet == b"Q" {
            last_refresh_mhz = None;
        }
        let mut last = last_frame.lock().unwrap();
        let mut guard = peer.lock().unwrap();
        let next_mode = match packet {
            b"V" => Mode::Waiting,
            b"Q" => Mode::Disabled,
            b"F" => {
                let mut tracker = releases.lock().unwrap();
                if tracker.is_none() {
                    match release::Tracker::open() {
                        Ok(new) => *tracker = Some(new),
                        Err(err) => eprintln!("virtual_composer_release_unavailable={err}"),
                    }
                }
                if tracker.is_some() {
                    Mode::Fenced
                } else {
                    Mode::Disabled
                }
            }
            b"R" if guard.mode == Mode::Waiting && releases.lock().unwrap().is_none() => {
                Mode::Legacy
            }
            b"R" => guard.mode,
            _ => continue,
        };
        if packet != b"F" || guard.mode != next_mode {
            guard.generation = generation.fetch_add(1, Ordering::AcqRel) + 1;
        }
        if next_mode == Mode::Fenced && guard.mode != Mode::Fenced {
            println!("virtual_composer_release_fences_ready");
        }
        guard.mode = next_mode;
        if packet == b"Q" {
            // The barrier follows all presentations already queued to this viewer.
            unsafe {
                libc::send(
                    rx_fd.as_raw_fd(),
                    c"Q".as_ptr().cast(),
                    1,
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                )
            };
        }
        drop(guard);

        if packet == b"R" && matches!(next_mode, Mode::Legacy | Mode::Fenced) {
            if let Some(frame) = last.as_mut() {
                // Replay is only legal while SurfaceFlinger still holds this client target.
                let ready = frame
                    .release_fence
                    .as_ref()
                    .is_none_or(|fence| release::fence_status(fence).ok() == Some(1));
                if ready {
                    let (_, release) = present_slot_inner(&peer, &slots, &releases, frame);
                    if release.is_some() {
                        frame.release_fence = release;
                    }
                }
            }
        }
    }
    // Lost acknowledgements are never treated as proof that a GPU read completed.
    peer.lock().unwrap().mode = Mode::Disabled;
    display_modes.lock().unwrap().anchor_ns = None;
}

fn finish_release(releases: &Mutex<Option<release::Tracker>>, seq: u64, slot: i32) {
    if let Some(tracker) = releases.lock().unwrap().as_mut() {
        if let Err(err) = tracker.complete(seq, slot) {
            eprintln!("virtual_composer_proxy_signal_err slot={slot} seq={seq} error={err}");
        }
    }
}

struct RefreshRateSync {
    state: Arc<(Mutex<(Option<u32>, bool)>, Condvar)>,
}

impl RefreshRateSync {
    fn spawn() -> Self {
        let state = Arc::new((Mutex::new((None, false)), Condvar::new()));
        let worker_state = Arc::clone(&state);
        std::thread::spawn(move || {
            let (lock, cvar) = &*worker_state;
            loop {
                let refresh_mhz = {
                    let mut guard = lock.lock().unwrap();
                    while guard.0.is_none() && !guard.1 {
                        guard = cvar.wait(guard).unwrap();
                    }
                    if guard.1 && guard.0.is_none() {
                        return;
                    }
                    guard.0.take()
                };
                if let Some(mhz) = refresh_mhz {
                    apply_refresh_rate_settings(mhz);
                }
            }
        });
        Self { state }
    }

    fn set(&self, refresh_mhz: u32) {
        let (lock, cvar) = &*self.state;
        let mut guard = lock.lock().unwrap();
        guard.0 = Some(refresh_mhz);
        cvar.notify_one();
    }
}

impl Drop for RefreshRateSync {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        let mut guard = lock.lock().unwrap();
        guard.1 = true;
        cvar.notify_one();
    }
}

fn format_refresh_hz(refresh_mhz: u32) -> String {
    let whole = refresh_mhz / 1000;
    let frac = refresh_mhz % 1000;
    if frac == 0 {
        whole.to_string()
    } else {
        format!("{whole}.{frac:03}")
            .trim_end_matches('0')
            .to_string()
    }
}

fn system_server_present() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
            if comm.trim() == "system_server" {
                return true;
            }
        }
    }
    false
}

fn apply_refresh_rate_settings(refresh_mhz: u32) {
    if !system_server_present() {
        return;
    }
    let hz = format_refresh_hz(refresh_mhz);
    for key in ["min_refresh_rate", "peak_refresh_rate"] {
        let _ = std::process::Command::new("/system/bin/settings")
            .args(["put", "system", key, &hz])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

fn initial_display_mode(fd: &OwnedFd) -> Option<DisplayMode> {
    let mut packet = [0u8; 21];
    // Leave the packet queued so the control loop also applies its refresh rate to Android.
    let len = unsafe {
        libc::recv(
            fd.as_raw_fd(),
            packet.as_mut_ptr().cast(),
            packet.len(),
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    if len != 20 {
        return None;
    }
    parse_display_mode(&packet[..20])
}

fn parse_display_info(packet: &[u8]) -> Option<(DisplayMode, u32)> {
    let [magic, version, width, height, refresh] = packet.as_chunks::<4>().0 else {
        return None;
    };
    if packet.len() != 20 {
        return None;
    }
    let width = i32::from_le_bytes(*width);
    let height = i32::from_le_bytes(*height);
    let refresh_mhz = u32::from_le_bytes(*refresh);
    if u32::from_le_bytes(*magic) != DISPLAY_MAGIC
        || u32::from_le_bytes(*version) != PACKET_VERSION
        || !(1..=4096).contains(&width)
        || !(1..=4096).contains(&height)
    {
        return None;
    }
    Some((
        DisplayMode {
            width,
            height,
            period_ns: display_period_ns(refresh_mhz)?,
        },
        refresh_mhz,
    ))
}

fn parse_display_mode(packet: &[u8]) -> Option<DisplayMode> {
    parse_display_info(packet).map(|(mode, _)| mode)
}

fn display_period_ns(refresh_mhz: u32) -> Option<i32> {
    (30_000..=240_000).contains(&refresh_mhz).then(|| {
        let rate = u64::from(refresh_mhz);
        ((1_000_000_000_000 + rate / 2) / rate) as i32
    })
}

fn parse_vsync_anchor(packet: &[u8], now_ns: i64) -> Option<(i32, i64)> {
    if packet.len() != 16 || !packet.starts_with(&VSYNC_MAGIC) {
        return None;
    }
    let refresh = u32::from_le_bytes(packet[4..8].try_into().ok()?);
    let ns = i64::from_le_bytes(packet[8..].try_into().ok()?);
    if ns <= 0 || ns < now_ns - VSYNC_ANCHOR_TTL_NS || ns > now_ns + 250_000_000 {
        return None;
    }
    Some((display_period_ns(refresh)?, ns))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_info_reports_fractional_refresh_and_rejects_bad_packets() {
        let mut packet = [DISPLAY_MAGIC, 1, 1080, 2400, 119_880]
            .map(u32::to_le_bytes)
            .concat();
        assert_eq!(
            parse_display_mode(&packet),
            Some(DisplayMode {
                width: 1080,
                height: 2400,
                period_ns: 8_341_675,
            })
        );
        assert_eq!(parse_display_mode(&packet[..19]), None);
        packet[16..].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(parse_display_mode(&packet), None);
    }

    #[test]
    fn queued_display_mode_is_available_before_the_control_loop() -> std::io::Result<()> {
        use std::os::unix::net::UnixDatagram;

        let (host, composer) = UnixDatagram::pair()?;
        let composer = OwnedFd::from(composer);
        assert_eq!(initial_display_mode(&composer), None);
        let words = [DISPLAY_MAGIC, PACKET_VERSION, 1440, 3120, 119_880].map(u32::to_le_bytes);
        let packet = words.as_flattened();
        host.send(packet)?;
        assert_eq!(
            initial_display_mode(&composer),
            Some(DisplayMode {
                width: 1440,
                height: 3120,
                period_ns: 8_341_675,
            })
        );
        let mut received = [0u8; 20];
        let (len, fds) = release::recv(composer.as_raw_fd(), &mut received)?.unwrap();
        assert_eq!(&received[..len], packet);
        assert!(fds.is_empty());
        Ok(())
    }

    #[test]
    fn format_refresh_hz_formats_integer_and_fractional_millihertz() {
        assert_eq!(format_refresh_hz(60_000), "60");
        assert_eq!(format_refresh_hz(120_000), "120");
        assert_eq!(format_refresh_hz(119_880), "119.88");
        assert_eq!(format_refresh_hz(90_500), "90.5");
        assert_eq!(format_refresh_hz(60_005), "60.005");
    }

    #[test]
    fn display_changes_wake_the_timer_without_interrupting_it_for_anchor_refreshes() {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let mut modes = DisplayModes {
            config_id: 0,
            active: DisplayMode::default(),
            anchor_ns: None,
            listeners: vec![sender],
        };
        modes.update(DisplayMode::default());
        assert!(receiver.try_recv().is_err());
        let mut mode = DisplayMode {
            width: 1600,
            height: 2560,
            period_ns: 8_333_333,
        };
        modes.update(mode);
        mode.period_ns = 16_666_667;
        modes.update(mode);
        assert_eq!(receiver.try_recv(), Ok(()));
        assert_eq!(modes.config_id, 2);
        assert_eq!(modes.active, mode);
        modes.accept_anchor(mode.period_ns, 1_000_000_000);
        modes.accept_anchor(mode.period_ns, 1_000_000_000 + i64::from(mode.period_ns));
        assert_eq!(modes.anchor_ns, Some(1_016_666_667));
        assert_eq!(receiver.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
        assert_eq!(modes.config_id, 2);
        mode.period_ns = 8_333_333;
        modes.update(mode);
        assert_eq!(modes.anchor_ns, None);
        assert_eq!(receiver.try_recv(), Ok(()));
    }

    #[test]
    fn vsync_anchor_checks_the_packet_and_monotonic_time_window() {
        let now = 3_000_000_000_i64;
        let mut packet = [0; 16];
        packet[..4].copy_from_slice(&VSYNC_MAGIC);
        packet[4..8].copy_from_slice(&120_000_u32.to_le_bytes());
        packet[8..].copy_from_slice(&now.to_le_bytes());
        assert_eq!(parse_vsync_anchor(&packet, now), Some((8_333_333, now)));
        assert_eq!(parse_vsync_anchor(&packet[..15], now), None);
        assert_eq!(
            parse_vsync_anchor(&packet, now + VSYNC_ANCHOR_TTL_NS + 1),
            None,
        );
        assert_eq!(parse_vsync_anchor(&packet, now - 250_000_001), None);
    }
}

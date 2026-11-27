//! Unix socket + memfd ring buffer client for Host FGS Camera Bridge.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::ptr;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_PACKET_LEN: usize = 64 * 1024;

pub const MSG_HELLO: u8 = 0x01;
pub const MSG_OPEN: u8 = 0x02;
pub const MSG_CLOSE: u8 = 0x03;
pub const MSG_CONFIGURE: u8 = 0x04;
pub const MSG_SET_CONTROL: u8 = 0x05;
pub const MSG_CAPTURE_JPEG: u8 = 0x06;

pub const MSG_STATUS: u8 = 0x81;
pub const MSG_FRAME_READY: u8 = 0x82;
pub const MSG_DEVICE_STATE: u8 = 0x83;
pub const MSG_JPEG_READY: u8 = 0x84;

pub const STATUS_OK: u8 = 0;
pub const STATUS_IN_USE: u8 = 1;
pub const STATUS_DISABLED: u8 = 2;
pub const STATUS_DISCONNECTED: u8 = 3;
pub const STATUS_ERROR: u8 = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct CameraProfileInfo {
    pub orientation: i32,
    pub active_w: u32,
    pub active_h: u32,
    pub phys_w_mm: f32,
    pub phys_h_mm: f32,
    pub yuv_sizes: Vec<(u32, u32)>,
    pub jpeg_sizes: Vec<(u32, u32)>,
}

#[derive(Clone, Debug)]
pub struct HelloInfo {
    pub slot_count: u32,
    pub slot_bytes: u32,
    pub yuv_slot_count: u32,
    pub jpeg_max_size: u32,
    pub back_orientation: u32,
    pub front_orientation: u32,
    pub has_back: bool,
    pub has_front: bool,
    pub profiles: [Option<CameraProfileInfo>; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct FrameMeta {
    pub camera_id: u32,
    pub slot_idx: u32,
    pub width: u32,
    pub height: u32,
    pub timestamp_ns: i64,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct JpegMeta {
    pub camera_id: u32,
    pub slot_idx: u32,
    pub byte_len: u32,
    pub width: u32,
    pub height: u32,
    pub seq: u64,
}

struct RingMapping {
    ptr: usize,
    len: usize,
    _fd: OwnedFd,
}

unsafe impl Send for RingMapping {}
unsafe impl Sync for RingMapping {}

impl Drop for RingMapping {
    fn drop(&mut self) {
        if self.ptr != 0 && self.len > 0 {
            unsafe {
                libc::munmap(self.ptr as *mut libc::c_void, self.len);
            }
            self.ptr = 0;
            self.len = 0;
        }
    }
}

pub struct RingFrame {
    pub meta: FrameMeta,
    ring: Arc<RingMapping>,
    offset: usize,
    len: usize,
}

impl RingFrame {
    pub fn as_bytes(&self) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                (self.ring.ptr as *const u8).add(self.offset),
                self.len,
            )
        }
    }
}

pub struct RingJpeg {
    pub meta: JpegMeta,
    ring: Arc<RingMapping>,
    offset: usize,
    len: usize,
}

impl RingJpeg {
    pub fn as_bytes(&self) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                (self.ring.ptr as *const u8).add(self.offset),
                self.len,
            )
        }
    }
}

struct SharedState {
    connected: bool,
    hello: Option<HelloInfo>,
    ring: Option<Arc<RingMapping>>,
    statuses: VecDeque<(u8, u8)>,
    latest_frame: [Option<FrameMeta>; 2],
    latest_jpeg: [Option<JpegMeta>; 2],
    device_status: [u8; 2],
    next_session_id: u64,
    active_session: [u64; 2],
}

fn parse_hello_payload(payload: &[u8]) -> io::Result<HelloInfo> {
    if payload.len() < 18 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected MSG_HELLO from camera relay",
        ));
    }
    let slot_count = u32::from_le_bytes(payload[0..4].try_into().unwrap());
    let slot_bytes = u32::from_le_bytes(payload[4..8].try_into().unwrap());
    let back_orientation = u32::from_le_bytes(payload[8..12].try_into().unwrap());
    let front_orientation = u32::from_le_bytes(payload[12..16].try_into().unwrap());
    let has_back = payload[16] != 0;
    let has_front = payload[17] != 0;

    let mut yuv_slot_count = slot_count;
    let mut jpeg_max_size = 2 * 1024 * 1024;
    let mut profiles: [Option<CameraProfileInfo>; 2] = [None, None];

    if payload.len() >= 24 && payload[18] == 2 {
        yuv_slot_count = u32::from(payload[19]).max(1);
        jpeg_max_size = u32::from_le_bytes(payload[20..24].try_into().unwrap()).max(512 * 1024);
        let mut cur = 24usize;
        let orientations = [back_orientation as i32, front_orientation as i32];
        let mut parsed_ok = true;
        for idx in 0..2 {
            if cur + 18 > payload.len() {
                parsed_ok = false;
                break;
            }
            let active_w = u32::from_le_bytes(payload[cur..cur + 4].try_into().unwrap());
            let active_h = u32::from_le_bytes(payload[cur + 4..cur + 8].try_into().unwrap());
            let phys_w_um = u32::from_le_bytes(payload[cur + 8..cur + 12].try_into().unwrap());
            let phys_h_um = u32::from_le_bytes(payload[cur + 12..cur + 16].try_into().unwrap());
            let yuv_count = u16::from_le_bytes(payload[cur + 16..cur + 18].try_into().unwrap()) as usize;
            cur += 18;
            if cur + yuv_count * 8 + 2 > payload.len() {
                parsed_ok = false;
                break;
            }
            let mut yuv_sizes = Vec::with_capacity(yuv_count);
            for _ in 0..yuv_count {
                let w = u32::from_le_bytes(payload[cur..cur + 4].try_into().unwrap());
                let h = u32::from_le_bytes(payload[cur + 4..cur + 8].try_into().unwrap());
                cur += 8;
                yuv_sizes.push((w, h));
            }
            let jpeg_count = u16::from_le_bytes(payload[cur..cur + 2].try_into().unwrap()) as usize;
            cur += 2;
            if cur + jpeg_count * 8 > payload.len() {
                parsed_ok = false;
                break;
            }
            let mut jpeg_sizes = Vec::with_capacity(jpeg_count);
            for _ in 0..jpeg_count {
                let w = u32::from_le_bytes(payload[cur..cur + 4].try_into().unwrap());
                let h = u32::from_le_bytes(payload[cur + 4..cur + 8].try_into().unwrap());
                cur += 8;
                jpeg_sizes.push((w, h));
            }
            profiles[idx] = Some(CameraProfileInfo {
                orientation: orientations[idx],
                active_w: active_w.max(16),
                active_h: active_h.max(16),
                phys_w_mm: (phys_w_um as f32 / 1000.0).max(0.5),
                phys_h_mm: (phys_h_um as f32 / 1000.0).max(0.5),
                yuv_sizes,
                jpeg_sizes,
            });
        }
        if !parsed_ok {
            profiles = [None, None];
        }
    }

    Ok(HelloInfo {
        slot_count,
        slot_bytes,
        yuv_slot_count,
        jpeg_max_size,
        back_orientation,
        front_orientation,
        has_back,
        has_front,
        profiles,
    })
}

pub struct HostClient {
    inner: Arc<(Mutex<SharedState>, Condvar)>,
    writer: Mutex<Option<UnixStream>>,
}

impl HostClient {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new((
                Mutex::new(SharedState {
                    connected: false,
                    hello: None,
                    ring: None,
                    statuses: VecDeque::new(),
                    latest_frame: [None, None],
                    latest_jpeg: [None, None],
                    device_status: [STATUS_OK, STATUS_OK],
                    next_session_id: 1,
                    active_session: [0, 0],
                }),
                Condvar::new(),
            )),
            writer: Mutex::new(None),
        })
    }

    pub fn ensure_connected(self: &Arc<Self>) -> io::Result<HelloInfo> {
        {
            let guard = self.inner.0.lock().unwrap();
            if guard.connected {
                if let Some(hello) = guard.hello.clone() {
                    return Ok(hello);
                }
            }
        }

        let mut stream = connect_stdin_socket()?;
        write_packet(&mut stream, MSG_HELLO, &[])?;
        let (msg_type, payload, fd) = recv_packet_with_fd(stream.as_raw_fd())?;
        if msg_type != MSG_HELLO {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "host camera relay not ready",
            ));
        }
        let hello = parse_hello_payload(&payload)?;
        let ring_fd = fd.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "MSG_HELLO missing memfd")
        })?;
        let ring_len = (hello.slot_count as usize).saturating_mul(hello.slot_bytes as usize);
        if ring_len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid ring buffer size",
            ));
        }
        let ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                ring_len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                ring_fd.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let mapping = Arc::new(RingMapping {
            ptr: ptr as usize,
            len: ring_len,
            _fd: ring_fd,
        });

        let reader = stream.try_clone()?;
        *self.writer.lock().unwrap() = Some(stream);
        {
            let mut guard = self.inner.0.lock().unwrap();
            guard.connected = true;
            guard.hello = Some(hello.clone());
            guard.ring = Some(mapping);
            guard.statuses.clear();
            guard.latest_frame = [None, None];
            guard.latest_jpeg = [None, None];
            guard.device_status = [STATUS_OK, STATUS_OK];
            guard.active_session = [0, 0];
        }

        let this = Arc::clone(self);
        thread::Builder::new()
            .name("vcam-host-reader".into())
            .spawn(move || this.reader_loop(reader))?;

        Ok(hello)
    }

    fn reader_loop(self: Arc<Self>, mut reader: UnixStream) {
        while let Ok((msg_type, payload)) = read_packet(&mut reader) {
            let mut guard = self.inner.0.lock().unwrap();
            match msg_type {
                MSG_STATUS if payload.len() >= 2 => {
                    guard.statuses.push_back((payload[0], payload[1]));
                }
                MSG_FRAME_READY if payload.len() >= 32 => {
                    let camera_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let slot_idx = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                    let width = u32::from_le_bytes(payload[8..12].try_into().unwrap());
                    let height = u32::from_le_bytes(payload[12..16].try_into().unwrap());
                    let timestamp_ns = i64::from_le_bytes(payload[16..24].try_into().unwrap());
                    let seq = u64::from_le_bytes(payload[24..32].try_into().unwrap());
                    if (camera_id as usize) < 2 {
                        let idx = camera_id as usize;
                        guard.device_status[idx] = STATUS_OK;
                        guard.latest_frame[idx] = Some(FrameMeta {
                            camera_id,
                            slot_idx,
                            width,
                            height,
                            timestamp_ns,
                            seq,
                        });
                    }
                }
                MSG_DEVICE_STATE if payload.len() >= 5 => {
                    let camera_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                    if (camera_id as usize) < 2 {
                        guard.device_status[camera_id as usize] = payload[4];
                        eprintln!("camera {camera_id}: host device_status={}", payload[4]);
                    }
                }
                MSG_JPEG_READY if payload.len() >= 28 => {
                    let camera_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let slot_idx = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                    let byte_len = u32::from_le_bytes(payload[8..12].try_into().unwrap());
                    let width = u32::from_le_bytes(payload[12..16].try_into().unwrap());
                    let height = u32::from_le_bytes(payload[16..20].try_into().unwrap());
                    let seq = u64::from_le_bytes(payload[20..28].try_into().unwrap());
                    if (camera_id as usize) < 2 {
                        guard.latest_jpeg[camera_id as usize] = Some(JpegMeta {
                            camera_id,
                            slot_idx,
                            byte_len,
                            width,
                            height,
                            seq,
                        });
                    }
                }
                _ => {}
            }
            self.inner.1.notify_all();
        }
        let mut guard = self.inner.0.lock().unwrap();
        guard.connected = false;
        self.inner.1.notify_all();
        *self.writer.lock().unwrap() = None;
    }

    fn send_request(self: &Arc<Self>, msg_type: u8, payload: &[u8]) -> io::Result<u8> {
        self.ensure_connected()?;
        {
            let mut writer_guard = self.writer.lock().unwrap();
            let Some(writer) = writer_guard.as_mut() else {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "camera relay disconnected",
                ));
            };
            write_packet(writer, msg_type, payload)?;
        }

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut guard = self.inner.0.lock().unwrap();
        loop {
            if let Some(pos) = guard.statuses.iter().position(|(req, _)| *req == msg_type) {
                let (_, status) = guard.statuses.remove(pos).unwrap();
                return Ok(status);
            }
            if !guard.connected {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "camera relay closed",
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "camera relay status timeout",
                ));
            }
            let (g, _) = self.inner.1.wait_timeout(guard, deadline - now).unwrap();
            guard = g;
        }
    }

    pub fn open(self: &Arc<Self>, camera_id: u32) -> io::Result<(u8, u64)> {
        let status = self.send_request(MSG_OPEN, &camera_id.to_le_bytes())?;
        if status == STATUS_OK && (camera_id as usize) < 2 {
            let idx = camera_id as usize;
            let mut guard = self.inner.0.lock().unwrap();
            let sid = guard.next_session_id;
            guard.next_session_id += 1;
            guard.active_session[idx] = sid;
            guard.latest_frame[idx] = None;
            guard.device_status[idx] = STATUS_OK;
            self.inner.1.notify_all();
            return Ok((status, sid));
        }
        Ok((status, 0))
    }

    pub fn close(self: &Arc<Self>, camera_id: u32, session_id: u64) -> io::Result<u8> {
        let idx = camera_id as usize;
        {
            let mut guard = self.inner.0.lock().unwrap();
            if idx >= 2 || session_id == 0 || guard.active_session[idx] != session_id {
                return Ok(STATUS_OK);
            }
            guard.active_session[idx] = 0;
            guard.latest_frame[idx] = None;
        }
        self.send_request(MSG_CLOSE, &camera_id.to_le_bytes())
    }

    pub fn hello_info(self: &Arc<Self>) -> Option<HelloInfo> {
        self.ensure_connected().ok()
    }

    pub fn configure(
        self: &Arc<Self>,
        camera_id: u32,
        session_id: u64,
        width: u32,
        height: u32,
        fps: u32,
        jpeg_width: u32,
        jpeg_height: u32,
    ) -> io::Result<u8> {
        let idx = camera_id as usize;
        {
            let guard = self.inner.0.lock().unwrap();
            if idx >= 2 || session_id == 0 || guard.active_session[idx] != session_id {
                return Ok(STATUS_DISCONNECTED);
            }
        }
        let mut payload = Vec::with_capacity(24);
        payload.extend_from_slice(&camera_id.to_le_bytes());
        payload.extend_from_slice(&width.to_le_bytes());
        payload.extend_from_slice(&height.to_le_bytes());
        payload.extend_from_slice(&fps.to_le_bytes());
        payload.extend_from_slice(&jpeg_width.to_le_bytes());
        payload.extend_from_slice(&jpeg_height.to_le_bytes());
        let status = self.send_request(MSG_CONFIGURE, &payload)?;
        if status == STATUS_OK {
            let mut guard = self.inner.0.lock().unwrap();
            if guard.active_session[idx] == session_id {
                guard.latest_frame[idx] = None;
                guard.latest_jpeg[idx] = None;
                guard.device_status[idx] = STATUS_OK;
                self.inner.1.notify_all();
            }
        }
        Ok(status)
    }

    pub fn capture_jpeg(
        self: &Arc<Self>,
        camera_id: u32,
        session_id: u64,
        orientation: i32,
        timeout: Duration,
    ) -> Option<RingJpeg> {
        let idx = camera_id as usize;
        if idx >= 2 || session_id == 0 {
            return None;
        }
        let prev_seq = {
            let guard = self.inner.0.lock().unwrap();
            if guard.active_session[idx] != session_id {
                return None;
            }
            guard.latest_jpeg[idx].map(|j| j.seq).unwrap_or(0)
        };
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&camera_id.to_le_bytes());
        payload.extend_from_slice(&orientation.to_le_bytes());
        if self.send_request(MSG_CAPTURE_JPEG, &payload).ok()? != STATUS_OK {
            return None;
        }
        let deadline = Instant::now() + timeout;
        let mut guard = self.inner.0.lock().unwrap();
        loop {
            if guard.active_session[idx] != session_id || !guard.connected {
                return None;
            }
            if let Some(meta) = guard.latest_jpeg[idx] {
                if meta.seq > prev_seq {
                    if let (Some(hello), Some(ring)) = (&guard.hello, &guard.ring) {
                        let slot_off = (meta.slot_idx as usize).saturating_mul(hello.slot_bytes as usize);
                        let need = meta.byte_len as usize;
                        if need > 0 && slot_off + need <= ring.len {
                            return Some(RingJpeg {
                                meta,
                                ring: Arc::clone(ring),
                                offset: slot_off,
                                len: need,
                            });
                        }
                    }
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (g, _) = self.inner.1.wait_timeout(guard, deadline - now).unwrap();
            guard = g;
        }
    }

    pub fn set_control(self: &Arc<Self>, camera_id: u32, torch_on: bool, zoom_x100: u32) -> io::Result<()> {
        if !self.inner.0.lock().unwrap().connected {
            return Ok(());
        }
        let mut payload = Vec::with_capacity(9);
        payload.extend_from_slice(&camera_id.to_le_bytes());
        payload.push(u8::from(torch_on));
        payload.extend_from_slice(&zoom_x100.to_le_bytes());
        let mut writer_guard = self.writer.lock().unwrap();
        if let Some(writer) = writer_guard.as_mut() {
            let _ = write_packet(writer, MSG_SET_CONTROL, &payload);
        }
        Ok(())
    }

    pub fn wait_frame(
        self: &Arc<Self>,
        camera_id: u32,
        last_seq: u64,
        timeout: Duration,
    ) -> Option<RingFrame> {
        let idx = camera_id as usize;
        if idx >= 2 {
            return None;
        }
        let deadline = Instant::now() + timeout;
        let mut guard = self.inner.0.lock().unwrap();
        loop {
            if let Some(meta) = guard.latest_frame[idx] {
                if meta.seq > last_seq {
                    if let (Some(hello), Some(ring)) = (&guard.hello, &guard.ring) {
                        let slot_off = (meta.slot_idx as usize).saturating_mul(hello.slot_bytes as usize);
                        let need = (meta.width as usize) * (meta.height as usize) * 3 / 2;
                        if need > 0 && slot_off + need <= ring.len {
                            return Some(RingFrame {
                                meta,
                                ring: Arc::clone(ring),
                                offset: slot_off,
                                len: need,
                            });
                        }
                    }
                }
            }
            if !guard.connected {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (g, _) = self.inner.1.wait_timeout(guard, deadline - now).unwrap();
            guard = g;
        }
    }
}

pub fn write_packet(w: &mut impl Write, msg_type: u8, payload: &[u8]) -> io::Result<()> {
    let mut hdr = [0u8; 5];
    hdr[0..4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    hdr[4] = msg_type;
    w.write_all(&hdr)?;
    if !payload.is_empty() {
        w.write_all(payload)?;
    }
    w.flush()
}

pub fn read_packet(r: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 5];
    r.read_exact(&mut hdr)?;
    let len = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
    if len > MAX_PACKET_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "camera packet too large",
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut payload)?;
    }
    Ok((hdr[4], payload))
}

fn recv_packet_with_fd(sock_fd: RawFd) -> io::Result<(u8, Vec<u8>, Option<OwnedFd>)> {
    let mut hdr = [0u8; 5];
    let mut iov = libc::iovec {
        iov_base: hdr.as_mut_ptr().cast(),
        iov_len: hdr.len(),
    };
    let mut cmsg_buf = [0usize; 8];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(&cmsg_buf) as _;

    let n = unsafe { libc::recvmsg(sock_fd, &mut msg, libc::MSG_WAITALL) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if (n as usize) < hdr.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "short MSG_HELLO header: bytes_read={n} bytes_expected={} control_len={} msg_flags={:#x}",
                hdr.len(),
                msg.msg_controllen,
                msg.msg_flags
            ),
        ));
    }
    let mut received_fd: Option<OwnedFd> = None;
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let mut fd_val: RawFd = -1;
                ptr::copy_nonoverlapping(
                    libc::CMSG_DATA(cmsg),
                    (&mut fd_val as *mut RawFd).cast::<u8>(),
                    std::mem::size_of::<RawFd>(),
                );
                if fd_val >= 0 {
                    received_fd = Some(OwnedFd::from_raw_fd(fd_val));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }
    eprintln!(
        "ssal-virtual-camera: hello_recv_from_relay fd_present={} control_truncated={} control_len={} msg_flags={:#x}",
        received_fd.is_some(),
        msg.msg_flags & libc::MSG_CTRUNC != 0,
        msg.msg_controllen,
        msg.msg_flags
    );

    let len = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
    if len > MAX_PACKET_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MSG_HELLO payload too large",
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        let mut done = 0;
        while done < len {
            let r = unsafe {
                libc::read(
                    sock_fd,
                    payload[done..].as_mut_ptr().cast(),
                    len - done,
                )
            };
            if r < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if r == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "EOF reading MSG_HELLO payload",
                ));
            }
            done += r as usize;
        }
    }
    Ok((hdr[4], payload, received_fd))
}

fn connect_stdin_socket() -> io::Result<UnixStream> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(0, &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "camera relay socket missing on stdin",
        ));
    }
    let dup_fd = unsafe { libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3) };
    if dup_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { UnixStream::from_raw_fd(dup_fd) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v2_hello_with_camera_profiles() {
        let mut p = Vec::new();
        p.extend_from_slice(&5u32.to_le_bytes()); // slot_count
        p.extend_from_slice(&(8u32 * 1024 * 1024).to_le_bytes()); // slot_bytes
        p.extend_from_slice(&90u32.to_le_bytes()); // back orient
        p.extend_from_slice(&270u32.to_le_bytes()); // front orient
        p.push(1);
        p.push(1);
        p.push(2); // version
        p.push(4); // yuv_slot_count
        p.extend_from_slice(&(8u32 * 1024 * 1024).to_le_bytes()); // jpeg_max_size
        // back profile
        p.extend_from_slice(&4000u32.to_le_bytes());
        p.extend_from_slice(&3000u32.to_le_bytes());
        p.extend_from_slice(&4800u32.to_le_bytes());
        p.extend_from_slice(&3600u32.to_le_bytes());
        p.extend_from_slice(&1u16.to_le_bytes());
        p.extend_from_slice(&1280u32.to_le_bytes());
        p.extend_from_slice(&960u32.to_le_bytes());
        p.extend_from_slice(&1u16.to_le_bytes());
        p.extend_from_slice(&4000u32.to_le_bytes());
        p.extend_from_slice(&3000u32.to_le_bytes());
        // front profile
        p.extend_from_slice(&3264u32.to_le_bytes());
        p.extend_from_slice(&2448u32.to_le_bytes());
        p.extend_from_slice(&3600u32.to_le_bytes());
        p.extend_from_slice(&2700u32.to_le_bytes());
        p.extend_from_slice(&1u16.to_le_bytes());
        p.extend_from_slice(&640u32.to_le_bytes());
        p.extend_from_slice(&480u32.to_le_bytes());
        p.extend_from_slice(&1u16.to_le_bytes());
        p.extend_from_slice(&3264u32.to_le_bytes());
        p.extend_from_slice(&2448u32.to_le_bytes());

        let hello = parse_hello_payload(&p).unwrap();
        assert_eq!(hello.slot_count, 5);
        assert_eq!(hello.yuv_slot_count, 4);
        assert_eq!(hello.jpeg_max_size, 8 * 1024 * 1024);
        let back = hello.profiles[0].as_ref().unwrap();
        assert_eq!((back.active_w, back.active_h), (4000, 3000));
        assert_eq!(back.yuv_sizes, vec![(1280, 960)]);
        assert_eq!(back.jpeg_sizes, vec![(4000, 3000)]);
        let front = hello.profiles[1].as_ref().unwrap();
        assert_eq!(front.orientation, 270);
        assert_eq!(front.jpeg_sizes, vec![(3264, 2448)]);
    }
}

use crate::daemon::surface::AllowedApp;
use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread::{self, JoinHandle};

const MAX_PACKET_LEN: usize = 64 * 1024;

pub(super) struct Relay {
    stop: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl Relay {
    pub(super) fn start(root: &Path, guest: UnixStream, app: Option<AllowedApp>) -> io::Result<Self> {
        let policy = ssal::guest_policy::runtime::load(root)?
            .ok_or_else(|| io::Error::other("Guest camera relay SELinux policy missing"))?;
        let context = policy.context("ssal_camera_ring", true)?;
        crate::diagnostics::selinux::require_guest_domain_mode(&policy, &context)?;
        let (stop, wake) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let mut relay = Self { stop, thread: None };
        relay.thread = Some(
            thread::Builder::new()
                .name("ssal-camera".into())
                .spawn(move || serve(guest, wake, app.as_ref(), &context))?,
        );
        Ok(relay)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.stop.shutdown(std::net::Shutdown::Both);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut guest: UnixStream, stop: UnixStream, app: Option<&AllowedApp>, context: &str) {
    let mut fds = [
        libc::pollfd {
            fd: guest.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: stop.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        if fds[0].revents != 0 {
            let mut hdr = [0u8; 5];
            if guest.read_exact(&mut hdr).is_err() {
                return;
            }
            if let Err(err) = forward(&mut guest, &stop, app, context) {
                eprintln!("GUEST_CAMERA_RELAY error={err}");
            }
            return;
        }
    }
}

fn credentials(socket: &UnixStream) -> io::Result<libc::ucred> {
    let mut creds = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of_val(&creds) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut creds as *mut libc::ucred).cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(creds)
}

fn forward(
    guest: &mut UnixStream,
    stop: &UnixStream,
    app: Option<&AllowedApp>,
    context: &str,
) -> io::Result<()> {
    let relay_sock = ssal::relay::camera_socket_path(Path::new(ssal::unix::ROOT));
    let mut host = match UnixStream::connect(&relay_sock) {
        Ok(stream) => {
            if credentials(&stream)?.uid != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Camera relay daemon UID mismatch",
                ));
            }
            stream
        }
        Err(relay_err) => {
            let Some(app) = app else {
                return Err(relay_err);
            };
            let path = Path::new(&app.socket_path).with_file_name("ssal-camera.sock");
            let stream = UnixStream::connect(&path).inspect_err(|err| {
                eprintln!(
                    "GUEST_CAMERA_RELAY connect_to_host path={} error={err}",
                    path.display()
                );
            })?;
            if credentials(&stream)?.uid != app.uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Host camera UID mismatch",
                ));
            }
            stream
        }
    };

    // Forward initial MSG_HELLO + memfd from Host FGS to Guest HAL.
    let (hdr, payload, fd) = recv_packet_with_fd(host.as_raw_fd()).inspect_err(|err| {
        eprintln!("GUEST_CAMERA_RELAY hello_recv_from_host error={err}");
    })?;
    eprintln!(
        "GUEST_CAMERA_RELAY hello_recv_from_host fd_present={}",
        fd.is_some()
    );
    let fd =
        fd.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Host HELLO missing memfd"))?;
    validate_ring(hdr[4], &payload, fd.as_raw_fd())?;
    send_ring_hello(guest.as_raw_fd(), &hdr, &payload, fd.as_raw_fd(), context)?;
    drop(fd);
    eprintln!(
        "GUEST_CAMERA_RELAY hello_send_to_guest fd_present=true bytes_sent={} ring_context={context}",
        hdr.len() + payload.len()
    );

    let mut fds = [
        libc::pollfd {
            fd: guest.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: host.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: stop.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];

    loop {
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if fds[2].revents != 0 {
            break;
        }
        if fds[0].revents != 0 {
            if !relay_one(guest, &mut host)? {
                break;
            }
        }
        if fds[1].revents != 0 {
            if !relay_one(&mut host, guest)? {
                break;
            }
        }
    }
    Ok(())
}

fn validate_ring(message: u8, payload: &[u8], fd: RawFd) -> io::Result<()> {
    if message != 1 || payload.len() < 18 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Host camera HELLO",
        ));
    }
    let slots = u64::from(u32::from_le_bytes(payload[..4].try_into().unwrap()));
    let slot_size = u64::from(u32::from_le_bytes(payload[4..8].try_into().unwrap()));
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let path = fs::read_link(format!("/proc/self/fd/{fd}"))?;
    if slots * slot_size == 0
        || u64::try_from(stat.st_size).ok() != Some(slots * slot_size)
        || path != Path::new("/memfd:ssal-camera-ring (deleted)")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Host camera ring memfd",
        ));
    }
    Ok(())
}

fn send_ring_hello(
    guest_fd: RawFd,
    hdr: &[u8; 5],
    payload: &[u8],
    ring_fd: RawFd,
    context: &str,
) -> io::Result<()> {
    if guest_fd < 2 || ring_fd < 2 {
        return Err(io::Error::other(
            "camera relay descriptors overlap standard streams",
        ));
    }
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        // The child uses only raw syscalls until _exit because the launcher is multithreaded.
        unsafe {
            if libc::dup2(ring_fd, 0) < 0
                || libc::dup2(guest_fd, 1) < 0
                || libc::syscall(libc::SYS_close_range, 2u32, u32::MAX, 0u32) != 0
            {
                libc::_exit(1);
            }
            let attr = libc::open(
                c"/proc/self/attr/current".as_ptr(),
                libc::O_WRONLY | libc::O_CLOEXEC,
            );
            if attr < 0
                || libc::write(attr, context.as_ptr().cast(), context.len())
                    != context.len() as isize
            {
                libc::_exit(2);
            }
            libc::close(attr);
            let read_only = libc::open(
                c"/proc/self/fd/0".as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC,
            );
            if read_only < 0 {
                libc::_exit(3);
            }
            // Reopening gives the file description the dedicated domain's SID.
            if send_packet_with_fd(1, hdr, payload, read_only)
                != (hdr.len() + payload.len()) as isize
            {
                libc::_exit(4);
            }
            libc::_exit(0);
        }
    }

    let mut status = 0;
    while unsafe { libc::waitpid(pid, &mut status, 0) } < 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
    if !libc::WIFEXITED(status) {
        return Err(io::Error::other(format!(
            "camera ring helper terminated: status={status:#x}"
        )));
    }
    match libc::WEXITSTATUS(status) {
        0 => Ok(()),
        stage => {
            let action = match stage {
                1 => "isolate descriptors",
                2 => "enter SELinux domain",
                3 => "reopen ring read-only",
                4 => "send HELLO with ring descriptor",
                _ => "complete handshake",
            };
            Err(io::Error::other(format!(
                "camera ring helper could not {action}"
            )))
        }
    }
}

fn relay_one(src: &mut impl io::Read, dst: &mut impl io::Write) -> io::Result<bool> {
    let mut hdr = [0u8; 5];
    match src.read_exact(&mut hdr) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
    if len > MAX_PACKET_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "camera packet too large",
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        src.read_exact(&mut payload)?;
    }
    dst.write_all(&hdr)?;
    if !payload.is_empty() {
        dst.write_all(&payload)?;
    }
    dst.flush()?;
    Ok(true)
}

fn recv_packet_with_fd(sock_fd: RawFd) -> io::Result<([u8; 5], Vec<u8>, Option<OwnedFd>)> {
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

    let n = unsafe {
        libc::recvmsg(
            sock_fd,
            &mut msg,
            libc::MSG_WAITALL | libc::MSG_CMSG_CLOEXEC,
        )
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if (n as usize) < hdr.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short MSG_HELLO header",
        ));
    }
    let mut received_fd: Option<OwnedFd> = None;
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let mut fd_val: RawFd = -1;
                std::ptr::copy_nonoverlapping(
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
            let r = unsafe { libc::read(sock_fd, payload[done..].as_mut_ptr().cast(), len - done) };
            if r < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if r == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"));
            }
            done += r as usize;
        }
    }
    Ok((hdr, payload, received_fd))
}

fn send_packet_with_fd(sock_fd: RawFd, hdr: &[u8; 5], payload: &[u8], fd: RawFd) -> isize {
    let mut iov = [
        libc::iovec {
            iov_base: hdr.as_ptr() as *mut libc::c_void,
            iov_len: hdr.len(),
        },
        libc::iovec {
            iov_base: payload.as_ptr() as *mut libc::c_void,
            iov_len: payload.len(),
        },
    ];
    let mut cmsg_buf = [0usize; 8];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_mut_ptr();
    msg.msg_iovlen = if payload.is_empty() { 1 } else { 2 };
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as _;
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        std::ptr::copy_nonoverlapping(
            (&fd as *const RawFd).cast::<u8>(),
            libc::CMSG_DATA(cmsg),
            std::mem::size_of::<RawFd>(),
        );
        libc::sendmsg(sock_fd, &msg, libc::MSG_NOSIGNAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_hello_passes_a_read_only_view_of_the_advertised_ring() -> io::Result<()> {
        use std::io::Write;

        let fd = unsafe { libc::memfd_create(c"ssal-camera-ring".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        assert_eq!(unsafe { libc::ftruncate(fd.as_raw_fd(), 4096) }, 0);
        let mut hello = [0u8; 18];
        hello[..4].copy_from_slice(&1u32.to_le_bytes());
        hello[4..8].copy_from_slice(&4096u32.to_le_bytes());
        validate_ring(1, &hello, fd.as_raw_fd())?;
        hello[0] = 2;
        assert!(validate_ring(1, &hello, fd.as_raw_fd()).is_err());
        hello[0] = 1;

        let read_only = fs::File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
        let (relay, guest) = UnixStream::pair()?;
        let header = [18, 0, 0, 0, 1];
        assert_eq!(
            send_packet_with_fd(relay.as_raw_fd(), &header, &hello, read_only.as_raw_fd()),
            23
        );
        let (received_header, received_hello, received_fd) =
            recv_packet_with_fd(guest.as_raw_fd())?;
        assert_eq!(
            (received_header, received_hello.as_slice()),
            (header, hello.as_slice())
        );
        let received_fd = received_fd.expect("SCM_RIGHTS should carry the ring");
        let flags = unsafe { libc::fcntl(received_fd.as_raw_fd(), libc::F_GETFL) };
        assert_eq!(flags & libc::O_ACCMODE, libc::O_RDONLY);
        fs::File::from(fd).write_all(b"ssal")?;
        let mut frame = [0u8; 4];
        fs::File::from(received_fd).read_exact(&mut frame)?;
        assert_eq!(&frame, b"ssal");
        Ok(())
    }
}

use crate::daemon::surface::AllowedApp;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};

const MAX_PACKET_LEN: usize = 64 * 1024;

pub(super) struct Relay {
    stop: UnixStream,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl Relay {
    pub(super) fn start(root: &Path, hal_pid: u32, app: AllowedApp) -> io::Result<Self> {
        let path = root.join("run/ssal/camera.sock");
        let _ = fs::remove_file(&path);
        let (stop, wake) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let listener = UnixListener::bind(&path)?;
        let mut relay = Self {
            stop,
            thread: None,
            path,
        };
        relay.thread = Some(
            thread::Builder::new()
                .name("ssal-camera".into())
                .spawn(move || serve(listener, wake, hal_pid, &app))?,
        );
        fs::set_permissions(&relay.path, fs::Permissions::from_mode(0o600))?;
        // Guest virtual-camera runs as cameraserver (uid 1047).
        if unsafe {
            libc::chown(
                std::ffi::CString::new(relay.path.as_os_str().as_encoded_bytes())?.as_ptr(),
                1047,
                !0,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(relay)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.stop.shutdown(std::net::Shutdown::Both);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn serve(listener: UnixListener, stop: UnixStream, hal_pid: u32, app: &AllowedApp) {
    let mut fds = [
        libc::pollfd {
            fd: listener.as_raw_fd(),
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
        if fds[1].revents != 0 {
            break;
        }
        let Ok((mut guest, _)) = listener.accept() else {
            break;
        };
        if credentials(&guest).is_ok_and(|peer| peer.uid == 1047 && peer.pid as u32 == hal_pid) {
            let _ = forward(&mut guest, &stop, app);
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

fn forward(guest: &mut UnixStream, stop: &UnixStream, app: &AllowedApp) -> io::Result<()> {
    let path = Path::new(&app.socket_path).with_file_name("ssal-camera.sock");
    let mut host = UnixStream::connect(path)?;
    if credentials(&host)?.uid != app.uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Host camera UID mismatch",
        ));
    }

    // Forward initial MSG_HELLO + memfd from Host FGS to Guest HAL.
    let (hdr, payload, fd) = recv_packet_with_fd(host.as_raw_fd())?;
    send_packet_with_fd(guest.as_raw_fd(), &hdr, &payload, fd.as_ref().map(|f| f.as_raw_fd()))?;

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
    let mut cmsg_buf = [0u8; 64];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = cmsg_buf.len() as _;

    let n = unsafe { libc::recvmsg(sock_fd, &mut msg, libc::MSG_WAITALL) };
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

fn send_packet_with_fd(
    sock_fd: RawFd,
    hdr: &[u8; 5],
    payload: &[u8],
    fd: Option<RawFd>,
) -> io::Result<()> {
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
    let mut cmsg_buf = [0u8; 64];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_mut_ptr();
    msg.msg_iovlen = if payload.is_empty() { 1 } else { 2 };
    if let Some(raw_fd) = fd {
        msg.msg_control = cmsg_buf.as_mut_ptr().cast();
        msg.msg_controllen = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as _;
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
            std::ptr::copy_nonoverlapping(
                (&raw_fd as *const RawFd).cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                std::mem::size_of::<RawFd>(),
            );
        }
    }
    let n = unsafe { libc::sendmsg(sock_fd, &msg, 0) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

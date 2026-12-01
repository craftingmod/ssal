use crate::daemon::surface::AllowedApp;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const AGENT_UID: u32 = 1000;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const BUF_BYTES: usize = 65_536;

pub(super) struct Relay {
    stop: UnixStream,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl Relay {
    pub(super) fn start(root: &Path, agent_pid: u32, app: Option<AllowedApp>) -> io::Result<Self> {
        let path = root.join("run/ssal/app-launcher.sock");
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
                .name("ssal-app-launcher".into())
                .spawn(move || serve(listener, wake, agent_pid, app.as_ref()))?,
        );
        fs::set_permissions(&relay.path, fs::Permissions::from_mode(0o600))?;
        if unsafe {
            libc::chown(
                std::ffi::CString::new(relay.path.as_os_str().as_encoded_bytes())?.as_ptr(),
                AGENT_UID,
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

fn serve(listener: UnixListener, stop: UnixStream, agent_pid: u32, app: Option<&AllowedApp>) {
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
        if credentials(&guest).is_ok_and(|peer| peer.uid == AGENT_UID && peer.pid as u32 == agent_pid)
        {
            if let Err(error) = forward(&mut guest, &stop, app) {
                eprintln!("GUEST_APP_RELAY=ERROR {error}");
            }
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

fn connect_host(app: Option<&AllowedApp>) -> io::Result<(UnixStream, bool)> {
    let relay_sock = ssal::relay::app_socket_path(Path::new(ssal::unix::ROOT));
    match UnixStream::connect(&relay_sock) {
        Ok(stream) => {
            if credentials(&stream)?.uid != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "App relay daemon UID mismatch",
                ));
            }
            eprintln!("GUEST_APP_RELAY=HOST_CONNECTED route=relayd");
            Ok((stream, true))
        }
        Err(relay_err) => {
            let Some(app) = app else {
                return Err(relay_err);
            };
            let path = Path::new(&app.socket_path).with_file_name("ssal-app.sock");
            let stream = UnixStream::connect(path)?;
            if credentials(&stream)?.uid != app.uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Host app UID mismatch",
                ));
            }
            eprintln!("GUEST_APP_RELAY=HOST_CONNECTED route=surface");
            Ok((stream, false))
        }
    }
}

fn forward(guest: &mut UnixStream, stop: &UnixStream, app: Option<&AllowedApp>) -> io::Result<()> {
    let (mut host, relay_graphics) = connect_host(app)?;
    host.set_write_timeout(Some(WRITE_TIMEOUT))?;
    guest.set_write_timeout(Some(WRITE_TIMEOUT))?;
    forward_bidirectional(guest, &mut host, stop, relay_graphics)
}

fn forward_bidirectional(
    guest: &mut UnixStream,
    host: &mut UnixStream,
    stop: &UnixStream,
    relay_graphics: bool,
) -> io::Result<()> {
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
    let mut buf = vec![0u8; BUF_BYTES];
    let mut app_offer = relay_graphics;
    let mut direct_host_first = !relay_graphics;
    loop {
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(io::Error::last_os_error());
        }
        if fds[2].revents != 0 {
            return Ok(());
        }
        if fds[0].revents != 0 {
            if std::mem::take(&mut app_offer) {
                if !ssal::relay::daemon::forward_app_graphics_offer(guest, host)? {
                    return Ok(());
                }
                continue;
            }
            let n = guest.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            host.write_all(&buf[..n])?;
        }
        if fds[1].revents != 0 {
            let n = host.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            if std::mem::take(&mut direct_host_first) && buf[0] == 3 {
                buf[0] = 5;
            }
            guest.write_all(&buf[..n])?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_bidirectional_bytes_until_close() {
        let (mut guest_tx, mut guest_rx) = UnixStream::pair().unwrap();
        let (mut host_tx, mut host_rx) = UnixStream::pair().unwrap();
        let (_stop_tx, stop_rx) = UnixStream::pair().unwrap();

        let worker =
            thread::spawn(move || forward_bidirectional(&mut guest_rx, &mut host_rx, &stop_rx, false));

        guest_tx.write_all(b"from-guest\n").unwrap();
        let mut from_guest = [0u8; 11];
        host_tx.read_exact(&mut from_guest).unwrap();
        assert_eq!(&from_guest, b"from-guest\n");

        host_tx.write_all(b"from-host\n").unwrap();
        let mut from_host = [0u8; 10];
        guest_tx.read_exact(&mut from_host).unwrap();
        assert_eq!(&from_host, b"from-host\n");

        drop(guest_tx);
        drop(host_tx);
        worker.join().unwrap().unwrap();
    }
}

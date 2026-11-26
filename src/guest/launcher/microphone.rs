use crate::daemon::surface::AllowedApp;
use ssal::namespace_mounts::Mounts;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(750);
const MAX_BYTES: usize = 16_384;
const INPUT_PROFILE: &str = r#"<profile name="" format="AUDIO_FORMAT_PCM_16_BIT" samplingRates="48000" channelMasks="AUDIO_CHANNEL_IN_MONO"/>"#;

pub(super) fn install_policy(mounts: &mut Mounts, root: &Path) -> io::Result<()> {
    let Some(target) = ["odm", "vendor", "system"]
        .iter()
        .map(|part| root.join(part).join("etc/audio_policy_configuration.xml"))
        .find(|path| path.is_file())
    else {
        return Ok(());
    };
    let original = fs::read_to_string(&target)?;
    let updated = input_policy(&original);
    if updated == original {
        return Ok(());
    }
    let path = root.join("run/ssal/microphone-policy.xml");
    fs::write(&path, updated)?;
    ssal::guest_policy::runtime::bind_file(mounts, root, &path, &target)
}

fn input_policy(xml: &str) -> String {
    // shortcut: adapt the inline primary input ports, support alternate policy layouts when needed.
    let ports = regex::Regex::new(
        r#"(?s)<!--.*?-->|(<mixPort\s+name="primary input"\s+role="sink"(?:[^<>]*[^/<>])?>)(.*?)</mixPort>"#,
    ).unwrap();
    let profiles = regex::Regex::new(r#"(?s)<!--.*?-->|(<profile\s+[^<>]*/>)"#).unwrap();
    ports
        .replace_all(xml, |m: &regex::Captures<'_>| {
            if let Some(open) = m.get(1) {
                let body = profiles.replace_all(&m[2], |p: &regex::Captures<'_>| {
                    if p.get(1).is_some() {
                        String::new()
                    } else {
                        p[0].to_owned()
                    }
                });
                format!(
                    "{open}{INPUT_PROFILE}{body}</mixPort>",
                    open = open.as_str()
                )
            } else {
                m[0].to_owned()
            }
        })
        .into_owned()
}

pub(super) struct Relay {
    stop: UnixStream,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl Relay {
    pub(super) fn start(root: &Path, hal_pid: u32, app: Option<AllowedApp>) -> io::Result<Self> {
        let path = root.join("run/ssal/mic.sock");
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
                .name("ssal-microphone".into())
                .spawn(move || serve(listener, wake, hal_pid, app.as_ref()))?,
        );
        fs::set_permissions(&relay.path, fs::Permissions::from_mode(0o600))?;
        // The Guest HAL runs as audioserver. The accepted connection is also checked by PID.
        if unsafe {
            libc::chown(
                std::ffi::CString::new(relay.path.as_os_str().as_encoded_bytes())?.as_ptr(),
                1041,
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

fn serve(listener: UnixListener, stop: UnixStream, hal_pid: u32, app: Option<&AllowedApp>) {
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
        if credentials(&guest).is_ok_and(|peer| peer.uid == 1041 && peer.pid as u32 == hal_pid) {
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

fn forward(guest: &mut UnixStream, stop: &UnixStream, app: Option<&AllowedApp>) -> io::Result<()> {
    let relay_sock = ssal::relay::mic_socket_path(Path::new(ssal::unix::ROOT));
    let mut host = match UnixStream::connect(&relay_sock) {
        Ok(stream) => {
            if credentials(&stream)?.uid != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Microphone relay daemon UID mismatch",
                ));
            }
            stream
        }
        Err(relay_err) => {
            let Some(app) = app else {
                return Err(relay_err);
            };
            let path = Path::new(&app.socket_path).with_file_name("ssal-mic.sock");
            let stream = UnixStream::connect(path)?;
            if credentials(&stream)?.uid != app.uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Host microphone UID mismatch",
                ));
            }
            stream
        }
    };
    for socket in [&*guest, &host] {
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
    }
    forward_pcm(guest, &mut host, || {
        (&*stop)
            .read(&mut [0u8])
            .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
    })
}

fn forward_pcm(
    guest: &mut (impl Read + Write),
    host: &mut (impl Read + Write),
    active: impl Fn() -> bool,
) -> io::Result<()> {
    let mut pcm = [0u8; MAX_BYTES];
    while active() {
        let mut request = [0u8; 4];
        guest.read_exact(&mut request)?;
        let bytes = u32::from_le_bytes(request) as usize;
        if bytes == 0 || bytes > pcm.len() || bytes % 2 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid microphone byte count",
            ));
        }
        host.write_all(&request)?;
        host.read_exact(&mut pcm[..bytes])?;
        if active() {
            guest.write_all(&pcm[..bytes])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn capture_bounds_requests_and_forwards_only_complete_pcm() {
        for request in [0u32, 1, MAX_BYTES as u32 + 2] {
            let mut guest = Cursor::new(request.to_le_bytes().to_vec());
            let mut host = Cursor::new(Vec::new());
            assert_eq!(
                forward_pcm(&mut guest, &mut host, || true)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
            assert!(host.into_inner().is_empty());
        }
        let mut guest = Cursor::new(vec![2, 0, 0, 0]);
        let mut host = Cursor::new(vec![0, 0, 0, 0, 33, 44]);
        assert!(forward_pcm(&mut guest, &mut host, || true).is_err());
        assert_eq!(guest.into_inner(), [2, 0, 0, 0, 33, 44]);
    }

    #[test]
    fn audio_policy_updates_capture_only() {
        let comment =
            r#"<!-- <mixPort name="primary input" role="sink"><profile name="old"/></mixPort> -->"#;
        let output = r#"<mixPort name="primary output" role="source">old</mixPort>"#;
        let input =
            r#"<mixPort name="primary input" role="sink"><profile name="old"/><gains/></mixPort>"#;
        let updated = input_policy(&format!("{comment}{output}{input}"));
        assert!(updated.starts_with(&format!("{comment}{output}")));
        assert!(updated.ends_with(&format!("{INPUT_PROFILE}<gains/></mixPort>")));
    }
}

//! Lightweight passthrough FUSE daemon (`ssal-fuse`) for Guest emulated storage.

mod abi;
mod fs;

use crate::abi::FUSE_BUFFER_SIZE;
use crate::fs::PassthroughFs;
use std::ffi::CString;
use std::fs::Permissions;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::thread;

const WORKER_COUNT: usize = 4;

fn path_to_cstr(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))
}

fn detach_mount(path: &Path) {
    if let Ok(cstr) = path_to_cstr(path) {
        let rc = unsafe { libc::umount2(cstr.as_ptr(), libc::MNT_DETACH) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            let raw = err.raw_os_error().unwrap_or(0);
            if raw != libc::EINVAL && raw != libc::ENOENT {
                eprintln!("ssal_fuse_umount_warn path={} err={err}", path.display());
            }
        }
    }
}

fn mount_fuse_with_opts(
    source_name: &str,
    fuse_fd: RawFd,
    target_mount: &Path,
    default_permissions: bool,
) -> io::Result<()> {
    let source = CString::new(source_name).unwrap();
    let target = path_to_cstr(target_mount)?;
    let fstype = CString::new("fuse").unwrap();
    let extra = if default_permissions {
        ",default_permissions"
    } else {
        ""
    };
    let opts = CString::new(format!(
        "fd={fuse_fd},rootmode=40000,user_id=0,group_id=0,allow_other{extra}"
    ))
    .unwrap();
    let flags = (libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC | libc::MS_NOATIME)
        as libc::c_ulong;
    let rc = unsafe {
        libc::mount(
            source.as_ptr(),
            target.as_ptr(),
            fstype.as_ptr(),
            flags,
            opts.as_ptr() as *const libc::c_void,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn mount_fuse(fuse_fd: RawFd, primary_mount: &Path) -> io::Result<()> {
    mount_fuse_with_opts("ssal-fuse", fuse_fd, primary_mount, true)
}

fn send_fd_over_socket(stream: &UnixStream, fd: RawFd) -> io::Result<()> {
    #[repr(C, align(8))]
    struct CmsgBuf([u8; 64]);

    let mut byte = [1u8; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr() as *mut libc::c_void,
        iov_len: byte.len(),
    };
    let mut cmsg_buf = CmsgBuf([0u8; 64]);
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) as usize };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.0.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = space as _;

    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        if cmsg.is_null() {
            return Err(io::Error::other("CMSG_FIRSTHDR returned null"));
        }
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        ptr::copy_nonoverlapping(
            &fd as *const RawFd as *const u8,
            libc::CMSG_DATA(cmsg),
            std::mem::size_of::<RawFd>(),
        );
    }

    let rc = unsafe { libc::sendmsg(stream.as_raw_fd(), &msg, 0) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn handle_decoy_client(stream: UnixStream, decoy_mount: &Path) -> Result<(), String> {
    detach_mount(decoy_mount);
    let fuse_dev = CString::new("/dev/fuse").unwrap();
    let decoy_fd = unsafe { libc::open(fuse_dev.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if decoy_fd < 0 {
        return Err(format!("open /dev/fuse: {}", io::Error::last_os_error()));
    }
    let res = (|| -> Result<(), String> {
        mount_fuse_with_opts("ssal-mp-decoy", decoy_fd, decoy_mount, false)
            .map_err(|e| format!("mount decoy {}: {e}", decoy_mount.display()))?;
        send_fd_over_socket(&stream, decoy_fd)
            .map_err(|e| format!("send decoy fd: {e}"))?;
        Ok(())
    })();
    unsafe {
        libc::close(decoy_fd);
    }
    res
}

fn start_decoy_server(decoy_mount: PathBuf, decoy_sock: PathBuf) -> Result<(), String> {
    std::fs::create_dir_all(&decoy_mount)
        .map_err(|e| format!("create decoy mount dir {}: {e}", decoy_mount.display()))?;
    let _ = std::fs::remove_file(&decoy_sock);
    let listener = UnixListener::bind(&decoy_sock)
        .map_err(|e| format!("bind decoy sock {}: {e}", decoy_sock.display()))?;
    std::fs::set_permissions(&decoy_sock, Permissions::from_mode(0o666))
        .map_err(|e| format!("chmod decoy sock {}: {e}", decoy_sock.display()))?;

    thread::Builder::new()
        .name("ssal-fuse-decoy".into())
        .spawn(move || {
            for conn in listener.incoming() {
                match conn {
                    Ok(stream) => match handle_decoy_client(stream, &decoy_mount) {
                        Ok(()) => eprintln!("ssal_fuse_decoy_issued mount={}", decoy_mount.display()),
                        Err(err) => eprintln!("ssal_fuse_decoy_err err={err}"),
                    },
                    Err(err) => {
                        eprintln!("ssal_fuse_decoy_accept_err err={err}");
                        break;
                    }
                }
            }
        })
        .map_err(|e| format!("spawn decoy thread: {e}"))?;
    Ok(())
}

fn bind_mount(source: &Path, target: &Path) -> io::Result<()> {
    let src = path_to_cstr(source)?;
    let dst = path_to_cstr(target)?;
    let rc = unsafe {
        libc::mount(
            src.as_ptr(),
            dst.as_ptr(),
            ptr::null(),
            libc::MS_BIND as libc::c_ulong,
            ptr::null(),
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn worker_loop(fuse_fd: RawFd, fs: Arc<PassthroughFs>) {
    let mut buf = vec![0u8; FUSE_BUFFER_SIZE];
    loop {
        let n = unsafe {
            libc::read(
                fuse_fd,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
            )
        };
        if n < 0 {
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) | Some(libc::EAGAIN) | Some(libc::ENOENT) => continue,
                Some(libc::ENODEV) => break,
                _ => {
                    eprintln!("ssal_fuse_read_err err={err}");
                    if fs.is_destroyed() {
                        break;
                    }
                    continue;
                }
            }
        }
        if n == 0 {
            break;
        }
        let reply = fs.handle_request(&buf[..n as usize]);
        if reply.is_empty() {
            continue;
        }
        let w = unsafe {
            libc::write(
                fuse_fd,
                reply.as_ptr() as *const libc::c_void,
                reply.len(),
            )
        };
        if w < 0 {
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ENOENT) => {}
                Some(libc::ENODEV) => break,
                _ => eprintln!("ssal_fuse_write_err err={err}"),
            }
        }
    }
}

fn serve(args: &[String]) -> Result<(), String> {
    let (decoy, rest) = if args.first().map(String::as_str) == Some("--decoy") {
        if args.len() < 5 {
            return Err(
                "usage: ssal-fuse serve [--decoy <decoy-mount> <decoy-sock>] <lower-dir> <primary-mount> [bind-target ...]"
                    .into(),
            );
        }
        (
            Some((PathBuf::from(&args[1]), PathBuf::from(&args[2]))),
            &args[3..],
        )
    } else {
        if args.len() < 2 {
            return Err(
                "usage: ssal-fuse serve [--decoy <decoy-mount> <decoy-sock>] <lower-dir> <primary-mount> [bind-target ...]"
                    .into(),
            );
        }
        (None, args)
    };
    let lower_dir = Path::new(&rest[0]);
    let primary_mount = Path::new(&rest[1]);
    let bind_targets: Vec<&Path> = rest[2..].iter().map(Path::new).collect();
    let debug = std::env::var_os("SSAL_FUSE_DEBUG").is_some();

    let lower_cstr = path_to_cstr(lower_dir).map_err(|e| format!("invalid lower dir: {e}"))?;
    let fs = Arc::new(
        PassthroughFs::open_root(&lower_cstr, debug)
            .map_err(|e| format!("open lower dir {}: {e}", lower_dir.display()))?,
    );

    let fuse_dev = CString::new("/dev/fuse").unwrap();
    let fuse_fd = unsafe { libc::open(fuse_dev.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fuse_fd < 0 {
        return Err(format!("open /dev/fuse: {}", io::Error::last_os_error()));
    }

    detach_mount(primary_mount);
    for target in &bind_targets {
        detach_mount(target);
    }

    mount_fuse(fuse_fd, primary_mount)
        .map_err(|e| format!("mount fuse on {}: {e}", primary_mount.display()))?;

    let mut workers = Vec::with_capacity(WORKER_COUNT);
    for idx in 0..WORKER_COUNT {
        let fs_ref = Arc::clone(&fs);
        let handle = thread::Builder::new()
            .name(format!("ssal-fuse-{idx}"))
            .spawn(move || worker_loop(fuse_fd, fs_ref))
            .map_err(|e| format!("spawn worker {idx}: {e}"))?;
        workers.push(handle);
    }

    // Bind targets only after workers are actively reading /dev/fuse so VFS never deadlocks.
    for target in &bind_targets {
        bind_mount(primary_mount, target)
            .map_err(|e| format!("bind {} -> {}: {e}", primary_mount.display(), target.display()))?;
    }

    if let Some((decoy_mount, decoy_sock)) = decoy {
        start_decoy_server(decoy_mount, decoy_sock)?;
    }

    println!("ssal_fuse_ready={}", primary_mount.display());
    let _ = io::stdout().flush();

    for worker in workers {
        let _ = worker.join();
    }
    unsafe {
        libc::close(fuse_fd);
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("serve") => serve(&args[2..]),
        _ => Err("usage: ssal-fuse serve <lower-dir> <primary-mount> [bind-target ...]".into()),
    };
    if let Err(err) = result {
        eprintln!("ssal-fuse: {err}");
        std::process::exit(1);
    }
}

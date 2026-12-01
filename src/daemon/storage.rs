use super::session::{guest_boot_state, ActiveGuest};
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;

const OP_STATUS: u8 = 1;
const OP_STAT: u8 = 2;
const OP_READDIR: u8 = 3;
const OP_OPEN: u8 = 4;
const OP_READ: u8 = 5;
const OP_WRITE: u8 = 6;
const OP_GET_SIZE: u8 = 7;
const OP_FSYNC: u8 = 8;
const OP_CLOSE: u8 = 9;
const OP_MKDIR: u8 = 10;
const OP_DELETE: u8 = 11;
const OP_RENAME: u8 = 12;

const FLAG_ACCMODE: u32 = 0x03;
const FLAG_CREAT: u32 = 0x40;
const FLAG_EXCL: u32 = 0x80;
const FLAG_TRUNC: u32 = 0x200;

const MEDIA_RW_UID: libc::uid_t = 1023;
const SDCARD_RW_GID: libc::gid_t = 1015;

const MAX_FRAME_LEN: usize = 4 * 1024 * 1024;
const MAX_READ_CHUNK: usize = 1024 * 1024;

pub(super) fn start(root: &Path, active_guest: ActiveGuest) -> io::Result<()> {
    let socket = root.join("run/storage.sock");
    if socket.exists() {
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let root = root.to_path_buf();
    thread::Builder::new()
        .name("ssald-storage".into())
        .spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        let ag = active_guest.clone();
                        thread::Builder::new()
                            .name("ssald-storage-conn".into())
                            .spawn(move || {
                                let _ = handle_connection(stream, ag);
                            })
                            .ok();
                    }
                    Err(err) => {
                        super::session::log(&root, &format!("storage accept: {err}"));
                    }
                }
            }
        })?;
    Ok(())
}

fn peer_root(s: &UnixStream) -> io::Result<bool> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid == 0)
}

fn handle_connection(mut stream: UnixStream, active_guest: ActiveGuest) -> io::Result<()> {
    if !peer_root(&stream)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "root peer required",
        ));
    }
    handle_stream(&mut stream, || open_live_guest_media_root(&active_guest))
}

fn open_live_guest_media_root(
    active_guest: &ActiveGuest,
) -> Result<(Option<String>, OwnedFd), i32> {
    let running = {
        let guard = active_guest.lock().unwrap();
        guard.clone()
    };
    let Some(running) = running else {
        return Err(libc::ENODEV);
    };
    if guest_boot_state(&running.session_dir) != "running" {
        return Err(libc::ENODEV);
    }
    let Ok(rel_session) = running.session_dir.strip_prefix("/") else {
        return Err(libc::EINVAL);
    };
    let proc_dir = PathBuf::from(format!("/proc/{}", running.pid));
    let Ok(guest_mnt_ns) = fs::read_link(proc_dir.join("ns/mnt")) else {
        return Err(libc::ENODEV);
    };
    let Ok(host_mnt_ns) = fs::read_link("/proc/self/ns/mnt") else {
        return Err(libc::EIO);
    };
    if guest_mnt_ns == host_mnt_ns {
        return Err(libc::ENODEV);
    }
    let path = proc_dir
        .join("root")
        .join(rel_session)
        .join("rootfs/data/media/0");
    let fd = open_dir_fd(&path).map_err(io_errno)?;
    if let (Ok(guest_st), Ok(host_st)) = (
        fstat_fd(fd.as_raw_fd()),
        fs::metadata("/data/media/0"),
    ) {
        use std::os::unix::fs::MetadataExt;
        let mut raw_guest: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut raw_guest) } == 0
            && (raw_guest.st_dev as u64, raw_guest.st_ino as u64) == (host_st.dev(), host_st.ino())
        {
            let _ = guest_st;
            return Err(libc::ENODEV);
        }
    }
    Ok((Some(running.profile), fd))
}

fn open_dir_fd(path: &Path) -> io::Result<OwnedFd> {
    let cstr = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let fd = unsafe {
        libc::open(
            cstr.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn handle_stream<F>(stream: &mut UnixStream, mut open_root: F) -> io::Result<()>
where
    F: FnMut() -> Result<(Option<String>, OwnedFd), i32>,
{
    let mut handles: HashMap<u64, File> = HashMap::new();
    let mut next_handle: u64 = 1;
    let mut len_buf = [0u8; 4];

    loop {
        match stream.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        let frame_len = u32::from_le_bytes(len_buf) as usize;
        if frame_len < 9 || frame_len > MAX_FRAME_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid storage frame length",
            ));
        }
        let mut frame = vec![0u8; frame_len];
        stream.read_exact(&mut frame)?;

        let req_id = u64::from_le_bytes(frame[0..8].try_into().unwrap());
        let op = frame[8];
        let body = &frame[9..];

        let result = dispatch_op(
            op,
            body,
            &mut handles,
            &mut next_handle,
            &mut open_root,
        );

        let mut resp = Vec::with_capacity(16);
        resp.extend_from_slice(&0u32.to_le_bytes());
        resp.extend_from_slice(&req_id.to_le_bytes());
        match result {
            Ok(payload) => {
                resp.extend_from_slice(&0i32.to_le_bytes());
                resp.extend_from_slice(&payload);
            }
            Err(errno) => {
                let code = if errno <= 0 { libc::EIO } else { errno };
                resp.extend_from_slice(&code.to_le_bytes());
            }
        }
        let payload_len = (resp.len() - 4) as u32;
        resp[0..4].copy_from_slice(&payload_len.to_le_bytes());
        stream.write_all(&resp)?;
    }
}

fn dispatch_op<F>(
    op: u8,
    body: &[u8],
    handles: &mut HashMap<u64, File>,
    next_handle: &mut u64,
    open_root: &mut F,
) -> Result<Vec<u8>, i32>
where
    F: FnMut() -> Result<(Option<String>, OwnedFd), i32>,
{
    match op {
        OP_STATUS => {
            if !body.is_empty() {
                return Err(libc::EINVAL);
            }
            match open_root() {
                Ok((profile, _fd)) => {
                    let name = profile.unwrap_or_default();
                    let name_bytes = name.as_bytes();
                    let mut out = Vec::with_capacity(3 + name_bytes.len());
                    out.push(1);
                    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
                    out.extend_from_slice(name_bytes);
                    Ok(out)
                }
                Err(_) => {
                    let mut out = Vec::with_capacity(3);
                    out.push(0);
                    out.extend_from_slice(&0u16.to_le_bytes());
                    Ok(out)
                }
            }
        }
        OP_STAT => {
            let (path, rest) = read_str(body)?;
            if !rest.is_empty() {
                return Err(libc::EINVAL);
            }
            let (_, root_fd) = open_root()?;
            let st = stat_relative(root_fd.as_raw_fd(), path)?;
            let mut out = Vec::with_capacity(21);
            out.push(u8::from(st.is_dir));
            out.extend_from_slice(&st.size.to_le_bytes());
            out.extend_from_slice(&st.mtime_ms.to_le_bytes());
            out.extend_from_slice(&st.mode.to_le_bytes());
            Ok(out)
        }
        OP_READDIR => {
            let (path, rest) = read_str(body)?;
            if !rest.is_empty() {
                return Err(libc::EINVAL);
            }
            let (_, root_fd) = open_root()?;
            let entries = readdir_relative(root_fd.as_raw_fd(), path)?;
            let mut out = Vec::with_capacity(4 + entries.len() * 32);
            out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
            for entry in entries {
                let name_bytes = entry.name.as_bytes();
                let name_len = u16::try_from(name_bytes.len()).map_err(|_| libc::ENAMETOOLONG)?;
                out.extend_from_slice(&name_len.to_le_bytes());
                out.extend_from_slice(name_bytes);
                out.push(u8::from(entry.is_dir));
                out.extend_from_slice(&entry.size.to_le_bytes());
                out.extend_from_slice(&entry.mtime_ms.to_le_bytes());
            }
            Ok(out)
        }
        OP_OPEN => {
            if body.len() < 4 {
                return Err(libc::EINVAL);
            }
            let flags = u32::from_le_bytes(body[0..4].try_into().unwrap());
            let (path, rest) = read_str(&body[4..])?;
            if !rest.is_empty() {
                return Err(libc::EINVAL);
            }
            let (_, root_fd) = open_root()?;
            let (file, size) = open_relative(root_fd.as_raw_fd(), path, flags)?;
            let handle = *next_handle;
            *next_handle = next_handle.wrapping_add(1).max(1);
            handles.insert(handle, file);
            let mut out = Vec::with_capacity(16);
            out.extend_from_slice(&handle.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            Ok(out)
        }
        OP_READ => {
            if body.len() != 20 {
                return Err(libc::EINVAL);
            }
            let handle = u64::from_le_bytes(body[0..8].try_into().unwrap());
            let offset = u64::from_le_bytes(body[8..16].try_into().unwrap());
            let req_len = u32::from_le_bytes(body[16..20].try_into().unwrap()) as usize;
            let file = handles.get(&handle).ok_or(libc::EBADF)?;
            let cap = req_len.min(MAX_READ_CHUNK);
            let mut buf = vec![0u8; cap];
            let n = file.read_at(&mut buf, offset).map_err(io_errno)?;
            buf.truncate(n);
            Ok(buf)
        }
        OP_WRITE => {
            if body.len() < 16 {
                return Err(libc::EINVAL);
            }
            let handle = u64::from_le_bytes(body[0..8].try_into().unwrap());
            let offset = u64::from_le_bytes(body[8..16].try_into().unwrap());
            let data = &body[16..];
            let file = handles.get(&handle).ok_or(libc::EBADF)?;
            let mut written = 0usize;
            while written < data.len() {
                let n = file
                    .write_at(&data[written..], offset + written as u64)
                    .map_err(io_errno)?;
                if n == 0 {
                    return Err(libc::EIO);
                }
                written += n;
            }
            Ok((written as u32).to_le_bytes().to_vec())
        }
        OP_GET_SIZE => {
            if body.len() != 8 {
                return Err(libc::EINVAL);
            }
            let handle = u64::from_le_bytes(body[0..8].try_into().unwrap());
            let file = handles.get(&handle).ok_or(libc::EBADF)?;
            let size = file.metadata().map_err(io_errno)?.len();
            Ok(size.to_le_bytes().to_vec())
        }
        OP_FSYNC => {
            if body.len() != 8 {
                return Err(libc::EINVAL);
            }
            let handle = u64::from_le_bytes(body[0..8].try_into().unwrap());
            let file = handles.get(&handle).ok_or(libc::EBADF)?;
            file.sync_data().map_err(io_errno)?;
            Ok(Vec::new())
        }
        OP_CLOSE => {
            if body.len() != 8 {
                return Err(libc::EINVAL);
            }
            let handle = u64::from_le_bytes(body[0..8].try_into().unwrap());
            handles.remove(&handle).ok_or(libc::EBADF)?;
            Ok(Vec::new())
        }
        OP_MKDIR => {
            let (path, rest) = read_str(body)?;
            if !rest.is_empty() {
                return Err(libc::EINVAL);
            }
            let (_, root_fd) = open_root()?;
            mkdir_relative(root_fd.as_raw_fd(), path)?;
            Ok(Vec::new())
        }
        OP_DELETE => {
            let (path, rest) = read_str(body)?;
            if !rest.is_empty() {
                return Err(libc::EINVAL);
            }
            let (_, root_fd) = open_root()?;
            delete_relative(root_fd.as_raw_fd(), path)?;
            Ok(Vec::new())
        }
        OP_RENAME => {
            let (old_path, rest) = read_str(body)?;
            let (new_path, rest) = read_str(rest)?;
            if !rest.is_empty() {
                return Err(libc::EINVAL);
            }
            let (_, root_fd) = open_root()?;
            rename_relative(root_fd.as_raw_fd(), old_path, new_path)?;
            Ok(Vec::new())
        }
        _ => Err(libc::ENOSYS),
    }
}

fn read_str(data: &[u8]) -> Result<(&str, &[u8]), i32> {
    if data.len() < 2 {
        return Err(libc::EINVAL);
    }
    let len = u16::from_le_bytes(data[0..2].try_into().unwrap()) as usize;
    if data.len() < 2 + len {
        return Err(libc::EINVAL);
    }
    let s = std::str::from_utf8(&data[2..2 + len]).map_err(|_| libc::EINVAL)?;
    Ok((s, &data[2 + len..]))
}

fn parse_components(path: &str) -> Result<Vec<CString>, i32> {
    if path.as_bytes().contains(&0) {
        return Err(libc::EINVAL);
    }
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(libc::EINVAL);
        }
        parts.push(CString::new(seg).map_err(|_| libc::EINVAL)?);
    }
    Ok(parts)
}

fn open_dir_chain(root_fd: RawFd, dirs: &[CString]) -> Result<OwnedFd, i32> {
    let cur = unsafe { libc::fcntl(root_fd, libc::F_DUPFD_CLOEXEC, 3) };
    if cur < 0 {
        return Err(last_errno());
    }
    let mut cur_fd = unsafe { OwnedFd::from_raw_fd(cur) };
    for seg in dirs {
        let next = unsafe {
            libc::openat(
                cur_fd.as_raw_fd(),
                seg.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next < 0 {
            return Err(last_errno());
        }
        cur_fd = unsafe { OwnedFd::from_raw_fd(next) };
    }
    Ok(cur_fd)
}

fn resolve_parent(root_fd: RawFd, path: &str) -> Result<(OwnedFd, CString), i32> {
    let mut parts = parse_components(path)?;
    let name = parts.pop().ok_or(libc::EINVAL)?;
    let parent = open_dir_chain(root_fd, &parts)?;
    Ok((parent, name))
}

struct StatInfo {
    is_dir: bool,
    size: u64,
    mtime_ms: i64,
    mode: u32,
}

struct DirEntryInfo {
    name: String,
    is_dir: bool,
    size: u64,
    mtime_ms: i64,
}

fn stat_from_libc(st: &libc::stat) -> StatInfo {
    let is_dir = (st.st_mode & libc::S_IFMT) == libc::S_IFDIR;
    let size = if is_dir { 0 } else { st.st_size.max(0) as u64 };
    let mtime_ms = (st.st_mtime as i64)
        .saturating_mul(1000)
        .saturating_add((st.st_mtime_nsec as i64) / 1_000_000);
    StatInfo {
        is_dir,
        size,
        mtime_ms,
        mode: st.st_mode as u32,
    }
}

fn fstat_fd(fd: RawFd) -> Result<StatInfo, i32> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(last_errno());
    }
    Ok(stat_from_libc(&st))
}

fn stat_relative(root_fd: RawFd, path: &str) -> Result<StatInfo, i32> {
    let parts = parse_components(path)?;
    if parts.is_empty() {
        return fstat_fd(root_fd);
    }
    let (parent, name) = resolve_parent(root_fd, path)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(last_errno());
    }
    Ok(stat_from_libc(&st))
}

fn readdir_relative(root_fd: RawFd, path: &str) -> Result<Vec<DirEntryInfo>, i32> {
    let parts = parse_components(path)?;
    let dir_fd = open_dir_chain(root_fd, &parts)?;
    let dir_ptr = unsafe { libc::fdopendir(dir_fd.as_raw_fd()) };
    if dir_ptr.is_null() {
        return Err(last_errno());
    }
    // fdopendir takes ownership of dir_fd on success.
    std::mem::forget(dir_fd);

    let mut entries = Vec::new();
    let mut result = Ok(());
    loop {
        clear_errno();
        let dent = unsafe { libc::readdir(dir_ptr) };
        if dent.is_null() {
            let err = last_errno();
            if err != 0 {
                result = Err(err);
            }
            break;
        }
        let c_name = unsafe { std::ffi::CStr::from_ptr((*dent).d_name.as_ptr()) };
        let Ok(name) = c_name.to_str() else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::fstatat(
                libc::dirfd(dir_ptr),
                c_name.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            continue;
        }
        if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK {
            continue;
        }
        let info = stat_from_libc(&st);
        entries.push(DirEntryInfo {
            name: name.to_owned(),
            is_dir: info.is_dir,
            size: info.size,
            mtime_ms: info.mtime_ms,
        });
    }
    unsafe { libc::closedir(dir_ptr) };
    result?;
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}

fn open_relative(root_fd: RawFd, path: &str, flags: u32) -> Result<(File, u64), i32> {
    let (parent, name) = resolve_parent(root_fd, path)?;
    let accmode = match flags & FLAG_ACCMODE {
        0 => libc::O_RDONLY,
        1 => libc::O_WRONLY,
        2 => libc::O_RDWR,
        _ => return Err(libc::EINVAL),
    };
    let mut oflags = accmode | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let creating = (flags & FLAG_CREAT) != 0;
    if creating {
        oflags |= libc::O_CREAT;
    }
    if (flags & FLAG_EXCL) != 0 {
        oflags |= libc::O_EXCL;
    }
    if (flags & FLAG_TRUNC) != 0 {
        oflags |= libc::O_TRUNC;
    }
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), oflags, 0o660) };
    if fd < 0 {
        return Err(last_errno());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let st = fstat_fd(file.as_raw_fd())?;
    if st.is_dir {
        return Err(libc::EISDIR);
    }
    if creating && unsafe { libc::geteuid() } == 0 {
        let _ = unsafe { libc::fchown(file.as_raw_fd(), MEDIA_RW_UID, SDCARD_RW_GID) };
    }
    Ok((file, st.size))
}

fn mkdir_relative(root_fd: RawFd, path: &str) -> Result<(), i32> {
    let (parent, name) = resolve_parent(root_fd, path)?;
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o770) } != 0 {
        return Err(last_errno());
    }
    if unsafe { libc::geteuid() } == 0 {
        let _ = unsafe {
            libc::fchownat(
                parent.as_raw_fd(),
                name.as_ptr(),
                MEDIA_RW_UID,
                SDCARD_RW_GID,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
    }
    Ok(())
}

fn delete_relative(root_fd: RawFd, path: &str) -> Result<(), i32> {
    let (parent, name) = resolve_parent(root_fd, path)?;
    delete_entry(parent.as_raw_fd(), &name)
}

fn delete_entry(parent_fd: RawFd, name: &CString) -> Result<(), i32> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(last_errno());
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), 0) } != 0 {
            return Err(last_errno());
        }
        return Ok(());
    }

    let dir_fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return Err(last_errno());
    }
    let dir_ptr = unsafe { libc::fdopendir(dir_fd) };
    if dir_ptr.is_null() {
        let err = last_errno();
        unsafe { libc::close(dir_fd) };
        return Err(err);
    }

    let mut children = Vec::new();
    let mut read_err = None;
    loop {
        clear_errno();
        let dent = unsafe { libc::readdir(dir_ptr) };
        if dent.is_null() {
            let err = last_errno();
            if err != 0 {
                read_err = Some(err);
            }
            break;
        }
        let c_name = unsafe { std::ffi::CStr::from_ptr((*dent).d_name.as_ptr()) };
        if c_name.to_bytes() == b"." || c_name.to_bytes() == b".." {
            continue;
        }
        children.push(c_name.to_owned());
    }
    if let Some(err) = read_err {
        unsafe { libc::closedir(dir_ptr) };
        return Err(err);
    }
    let raw_dir_fd = unsafe { libc::dirfd(dir_ptr) };
    for child in &children {
        if let Err(err) = delete_entry(raw_dir_fd, child) {
            unsafe { libc::closedir(dir_ptr) };
            return Err(err);
        }
    }
    unsafe { libc::closedir(dir_ptr) };

    if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err(last_errno());
    }
    Ok(())
}

fn rename_relative(root_fd: RawFd, old_path: &str, new_path: &str) -> Result<(), i32> {
    let (old_parent, old_name) = resolve_parent(root_fd, old_path)?;
    let (new_parent, new_name) = resolve_parent(root_fd, new_path)?;
    if unsafe {
        libc::renameat(
            old_parent.as_raw_fd(),
            old_name.as_ptr(),
            new_parent.as_raw_fd(),
            new_name.as_ptr(),
        )
    } != 0
    {
        return Err(last_errno());
    }
    Ok(())
}

fn clear_errno() {
    #[cfg(target_os = "android")]
    unsafe {
        *libc::__errno() = 0;
    }
    #[cfg(not(target_os = "android"))]
    unsafe {
        *libc::__errno_location() = 0;
    }
}

fn last_errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

fn io_errno(err: io::Error) -> i32 {
    err.raw_os_error().unwrap_or(libc::EIO)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send_req(stream: &mut UnixStream, req_id: u64, op: u8, body: &[u8]) -> (i32, Vec<u8>) {
        let mut frame = Vec::with_capacity(13 + body.len());
        let len = (9 + body.len()) as u32;
        frame.extend_from_slice(&len.to_le_bytes());
        frame.extend_from_slice(&req_id.to_le_bytes());
        frame.push(op);
        frame.extend_from_slice(body);
        stream.write_all(&frame).unwrap();

        let mut len_buf = [0u8; 4];
        stream.read_exact(&mut len_buf).unwrap();
        let resp_len = u32::from_le_bytes(len_buf) as usize;
        let mut resp = vec![0u8; resp_len];
        stream.read_exact(&mut resp).unwrap();
        let got_id = u64::from_le_bytes(resp[0..8].try_into().unwrap());
        assert_eq!(got_id, req_id);
        let errno = i32::from_le_bytes(resp[8..12].try_into().unwrap());
        (errno, resp[12..].to_vec())
    }

    fn encode_str(s: &str) -> Vec<u8> {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(2 + b.len());
        out.extend_from_slice(&(b.len() as u16).to_le_bytes());
        out.extend_from_slice(b);
        out
    }

    #[test]
    fn storage_protocol_crud_and_traversal_guard() {
        let root = std::env::temp_dir().join(format!("ssal-storage-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let (mut client, mut server) = UnixStream::pair().unwrap();
        let root_clone = root.clone();
        let server_thread = thread::spawn(move || {
            handle_stream(&mut server, || {
                let fd = open_dir_fd(&root_clone).map_err(io_errno)?;
                Ok((Some("default".into()), fd))
            })
            .unwrap();
        });

        let (err, status) = send_req(&mut client, 1, OP_STATUS, &[]);
        assert_eq!(err, 0);
        assert_eq!(status[0], 1);

        let (err, _) = send_req(&mut client, 2, OP_MKDIR, &encode_str("Download"));
        assert_eq!(err, 0);

        let mut open_body = (2u32 | FLAG_CREAT).to_le_bytes().to_vec();
        open_body.extend_from_slice(&encode_str("Download/hello.txt"));
        let (err, opened) = send_req(&mut client, 3, OP_OPEN, &open_body);
        assert_eq!(err, 0);
        let handle = u64::from_le_bytes(opened[0..8].try_into().unwrap());

        let mut write_body = handle.to_le_bytes().to_vec();
        write_body.extend_from_slice(&0u64.to_le_bytes());
        write_body.extend_from_slice(b"hello guest");
        let (err, written) = send_req(&mut client, 4, OP_WRITE, &write_body);
        assert_eq!(err, 0);
        assert_eq!(u32::from_le_bytes(written.try_into().unwrap()), 11);

        let mut read_body = handle.to_le_bytes().to_vec();
        read_body.extend_from_slice(&6u64.to_le_bytes());
        read_body.extend_from_slice(&5u32.to_le_bytes());
        let (err, data) = send_req(&mut client, 5, OP_READ, &read_body);
        assert_eq!(err, 0);
        assert_eq!(&data, b"guest");

        let (err, _) = send_req(&mut client, 6, OP_CLOSE, &handle.to_le_bytes());
        assert_eq!(err, 0);

        let mut rename_body = encode_str("Download/hello.txt");
        rename_body.extend_from_slice(&encode_str("Download/world.txt"));
        let (err, _) = send_req(&mut client, 7, OP_RENAME, &rename_body);
        assert_eq!(err, 0);

        let (err, _) = send_req(&mut client, 8, OP_STAT, &encode_str("../etc/passwd"));
        assert_eq!(err, libc::EINVAL);

        let (err, _) = send_req(&mut client, 9, OP_DELETE, &encode_str("Download"));
        assert_eq!(err, 0);

        drop(client);
        server_thread.join().unwrap();
        let _ = fs::remove_dir_all(&root);
    }
}

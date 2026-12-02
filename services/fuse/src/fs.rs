//! Passthrough FUSE filesystem mapping `/data/media` (`1023:1015`) to `0:9997` (`everybody`).

use crate::abi::*;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::mem::size_of;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::RawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LOWER_UID: libc::uid_t = 1023; // media_rw
const LOWER_GID: libc::gid_t = 1015; // sdcard_rw
const EXPOSED_UID: u32 = 0; // root
const EXPOSED_GID: u32 = 9997; // everybody
const EXPOSED_DIR_MODE: u32 = 0o771;
const EXPOSED_FILE_MODE: u32 = 0o660;
const LOWER_DIR_MODE: libc::mode_t = 0o770;
const LOWER_FILE_MODE: libc::mode_t = 0o660;
const ENTRY_VALID_SECS: u64 = 1;
const ATTR_VALID_SECS: u64 = 1;
const AID_APP_START: u32 = 10_000;
const AID_USER_OFFSET: u32 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum NodeScope {
    Root,
    User(u32),
    Android(u32),
    AppDataRoot(u32),
    AppPkg { user_id: u32, pkg: Arc<str> },
    Shared,
}

impl NodeScope {
    fn is_app_scoped(&self) -> bool {
        matches!(self, NodeScope::AppDataRoot(_) | NodeScope::AppPkg { .. })
    }
}

fn child_scope(parent: &NodeScope, name: &str) -> NodeScope {
    match parent {
        NodeScope::Root => match name.parse::<u32>() {
            Ok(user_id) => NodeScope::User(user_id),
            Err(_) => NodeScope::Shared,
        },
        NodeScope::User(user_id) => {
            if name.eq_ignore_ascii_case("android") {
                NodeScope::Android(*user_id)
            } else {
                NodeScope::Shared
            }
        }
        NodeScope::Android(user_id) => {
            if name.eq_ignore_ascii_case("data") || name.eq_ignore_ascii_case("obb") {
                NodeScope::AppDataRoot(*user_id)
            } else {
                NodeScope::Shared
            }
        }
        NodeScope::AppDataRoot(user_id) => {
            if name != "." && name != ".." && !name.is_empty() {
                NodeScope::AppPkg {
                    user_id: *user_id,
                    pkg: Arc::from(name),
                }
            } else {
                NodeScope::AppDataRoot(*user_id)
            }
        }
        NodeScope::AppPkg { user_id, pkg } => NodeScope::AppPkg {
            user_id: *user_id,
            pkg: Arc::clone(pkg),
        },
        NodeScope::Shared => NodeScope::Shared,
    }
}

struct PackageUidCache {
    path: Option<PathBuf>,
    map: HashMap<String, u32>,
    mtime_sec: i64,
    mtime_nsec: i64,
    size: u64,
    available: bool,
    last_check: Option<Instant>,
}

fn parse_packages_list(content: &str) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(pkg) = parts.next() else {
            continue;
        };
        let Some(uid_str) = parts.next() else {
            continue;
        };
        if let Ok(app_id) = uid_str.parse::<u32>() {
            map.insert(pkg.to_owned(), app_id);
        }
    }
    map
}

impl PackageUidCache {
    fn from_lower_dir(lower_dir: &CStr) -> Self {
        let path = Path::new(std::ffi::OsStr::from_bytes(lower_dir.to_bytes()))
            .parent()
            .map(|p| p.join("system/packages.list"));
        let mut cache = Self {
            path,
            map: HashMap::new(),
            mtime_sec: 0,
            mtime_nsec: 0,
            size: 0,
            available: false,
            last_check: None,
        };
        cache.refresh(true);
        cache
    }

    fn refresh(&mut self, force: bool) {
        let Some(path) = self.path.as_ref() else {
            self.available = false;
            return;
        };
        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(_) => {
                self.available = false;
                self.last_check = Some(Instant::now());
                return;
            }
        };
        let mtime_sec = meta.mtime();
        let mtime_nsec = meta.mtime_nsec();
        let size = meta.size();
        self.last_check = Some(Instant::now());
        if !force
            && self.available
            && self.mtime_sec == mtime_sec
            && self.mtime_nsec == mtime_nsec
            && self.size == size
        {
            return;
        }
        if let Ok(content) = fs::read_to_string(path) {
            self.map = parse_packages_list(&content);
            self.mtime_sec = mtime_sec;
            self.mtime_nsec = mtime_nsec;
            self.size = size;
            self.available = true;
        } else {
            self.available = false;
        }
    }

    fn lookup_app_id(&mut self, pkg: &str) -> Option<Option<u32>> {
        let stale = self
            .last_check
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if stale || !self.available || !self.map.contains_key(pkg) {
            self.refresh(false);
        }
        if !self.available {
            return None;
        }
        Some(self.map.get(pkg).copied())
    }
}

#[derive(Debug)]
struct OwnedFd(RawFd);

impl OwnedFd {
    fn as_raw(&self) -> RawFd {
        self.0
    }
}

impl Drop for OwnedFd {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

#[derive(Clone)]
struct InodeEntry {
    fd: Arc<OwnedFd>,
    dev: u64,
    ino: u64,
    lookup_count: u64,
    scope: NodeScope,
}

struct InodeTable {
    next_nodeid: u64,
    by_id: HashMap<u64, InodeEntry>,
    by_dev_ino: HashMap<(u64, u64), u64>,
}

impl InodeTable {
    fn new(root_fd: OwnedFd, dev: u64, ino: u64) -> Self {
        let mut by_id = HashMap::new();
        let mut by_dev_ino = HashMap::new();
        by_id.insert(
            FUSE_ROOT_ID,
            InodeEntry {
                fd: Arc::new(root_fd),
                dev,
                ino,
                lookup_count: u64::MAX,
                scope: NodeScope::Root,
            },
        );
        by_dev_ino.insert((dev, ino), FUSE_ROOT_ID);
        Self {
            next_nodeid: FUSE_ROOT_ID + 1,
            by_id,
            by_dev_ino,
        }
    }

    fn get_fd(&self, nodeid: u64) -> Option<Arc<OwnedFd>> {
        self.by_id.get(&nodeid).map(|e| Arc::clone(&e.fd))
    }

    fn get_fd_and_scope(&self, nodeid: u64) -> Option<(Arc<OwnedFd>, NodeScope)> {
        self.by_id
            .get(&nodeid)
            .map(|e| (Arc::clone(&e.fd), e.scope.clone()))
    }

    fn lookup_or_insert(&mut self, fd: OwnedFd, dev: u64, ino: u64, scope: NodeScope) -> u64 {
        if let Some(&existing_id) = self.by_dev_ino.get(&(dev, ino)) {
            if let Some(entry) = self.by_id.get_mut(&existing_id) {
                if existing_id != FUSE_ROOT_ID {
                    entry.lookup_count = entry.lookup_count.saturating_add(1);
                    if entry.scope == NodeScope::Shared && scope != NodeScope::Shared {
                        entry.scope = scope;
                    }
                }
                return existing_id;
            }
        }
        let id = self.next_nodeid;
        self.next_nodeid += 1;
        self.by_id.insert(
            id,
            InodeEntry {
                fd: Arc::new(fd),
                dev,
                ino,
                lookup_count: 1,
                scope,
            },
        );
        self.by_dev_ino.insert((dev, ino), id);
        id
    }

    fn forget(&mut self, nodeid: u64, nlookup: u64) {
        if nodeid == FUSE_ROOT_ID {
            return;
        }
        let remove = if let Some(entry) = self.by_id.get_mut(&nodeid) {
            entry.lookup_count = entry.lookup_count.saturating_sub(nlookup);
            entry.lookup_count == 0
        } else {
            false
        };
        if remove {
            if let Some(entry) = self.by_id.remove(&nodeid) {
                self.by_dev_ino.remove(&(entry.dev, entry.ino));
            }
        }
    }
}

#[derive(Clone)]
struct CachedDirEntry {
    ino: u64,
    typ: u32,
    name: Vec<u8>,
}

struct DirHandle {
    fd: Arc<OwnedFd>,
    scope: NodeScope,
    entries: Mutex<Option<Vec<CachedDirEntry>>>,
}

struct HandleTable {
    next_fh: AtomicU64,
    files: Mutex<HashMap<u64, Arc<OwnedFd>>>,
    dirs: Mutex<HashMap<u64, Arc<DirHandle>>>,
}

impl HandleTable {
    fn new() -> Self {
        Self {
            next_fh: AtomicU64::new(1),
            files: Mutex::new(HashMap::new()),
            dirs: Mutex::new(HashMap::new()),
        }
    }

    fn insert_file(&self, fd: OwnedFd) -> u64 {
        let fh = self.next_fh.fetch_add(1, Ordering::Relaxed);
        self.files.lock().unwrap().insert(fh, Arc::new(fd));
        fh
    }

    fn get_file(&self, fh: u64) -> Option<Arc<OwnedFd>> {
        self.files.lock().unwrap().get(&fh).map(Arc::clone)
    }

    fn remove_file(&self, fh: u64) {
        self.files.lock().unwrap().remove(&fh);
    }

    fn insert_dir(&self, fd: OwnedFd, scope: NodeScope) -> u64 {
        let fh = self.next_fh.fetch_add(1, Ordering::Relaxed);
        self.dirs.lock().unwrap().insert(
            fh,
            Arc::new(DirHandle {
                fd: Arc::new(fd),
                scope,
                entries: Mutex::new(None),
            }),
        );
        fh
    }

    fn get_dir(&self, fh: u64) -> Option<Arc<DirHandle>> {
        self.dirs.lock().unwrap().get(&fh).map(Arc::clone)
    }

    fn remove_dir(&self, fh: u64) {
        self.dirs.lock().unwrap().remove(&fh);
    }
}

pub struct PassthroughFs {
    inodes: Mutex<InodeTable>,
    handles: HandleTable,
    packages: Mutex<PackageUidCache>,
    debug: bool,
    destroyed: AtomicBool,
}

impl PassthroughFs {
    pub fn open_root(lower_dir: &CStr, debug: bool) -> io::Result<Self> {
        let raw_fd = unsafe {
            libc::open(
                lower_dir.as_ptr(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if raw_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let root_fd = OwnedFd(raw_fd);
        let st = fstat_empty(root_fd.as_raw()).map_err(io::Error::from_raw_os_error)?;
        Ok(Self {
            inodes: Mutex::new(InodeTable::new(root_fd, st.st_dev as u64, st.st_ino as u64)),
            handles: HandleTable::new(),
            packages: Mutex::new(PackageUidCache::from_lower_dir(lower_dir)),
            debug,
            destroyed: AtomicBool::new(false),
        })
    }

    pub fn is_destroyed(&self) -> bool {
        self.destroyed.load(Ordering::Relaxed)
    }

    /// Dispatches one FUSE request and returns the serialized response bytes (empty for FORGET/BATCH_FORGET).
    pub fn handle_request(&self, req: &[u8]) -> Vec<u8> {
        let Some((hdr, body)) = read_struct::<FuseInHeader>(req) else {
            return Vec::new();
        };
        match hdr.opcode {
            FUSE_FORGET => {
                if let Some((forget, _)) = read_struct::<FuseForgetIn>(body) {
                    self.inodes.lock().unwrap().forget(hdr.nodeid, forget.nlookup);
                }
                Vec::new()
            }
            FUSE_BATCH_FORGET => {
                if let Some((batch, mut rest)) = read_struct::<FuseBatchForgetIn>(body) {
                    let mut inodes = self.inodes.lock().unwrap();
                    for _ in 0..batch.count {
                        let Some((item, next)) = read_struct::<FuseForgetOne>(rest) else {
                            break;
                        };
                        inodes.forget(item.nodeid, item.nlookup);
                        rest = next;
                    }
                }
                Vec::new()
            }
            _ => {
                let res = self.dispatch_reply(&hdr, body);
                match res {
                    Ok(payload) => reply_ok(hdr.unique, &payload),
                    Err(errno) => {
                        let suppress = !self.debug
                            && hdr.opcode == FUSE_LOOKUP
                            && errno == libc::ENOENT;
                        if !suppress {
                            eprintln!(
                                "ssal_fuse_err op={} uid={} pid={} nodeid={} errno={}",
                                hdr.opcode, hdr.uid, hdr.pid, hdr.nodeid, errno
                            );
                        }
                        reply_err(hdr.unique, errno)
                    }
                }
            }
        }
    }

    fn dispatch_reply(&self, hdr: &FuseInHeader, body: &[u8]) -> Result<Vec<u8>, i32> {
        match hdr.opcode {
            FUSE_INIT => self.op_init(body),
            FUSE_DESTROY => {
                self.destroyed.store(true, Ordering::Relaxed);
                Ok(Vec::new())
            }
            FUSE_LOOKUP => self.op_lookup(hdr.uid, hdr.nodeid, body),
            FUSE_GETATTR => self.op_getattr(hdr.uid, hdr.nodeid, body),
            FUSE_SETATTR => self.op_setattr(hdr.uid, hdr.nodeid, body),
            FUSE_MKDIR => self.op_mkdir(hdr.uid, hdr.nodeid, body),
            FUSE_UNLINK => self.op_unlink(hdr.uid, hdr.nodeid, body, false),
            FUSE_RMDIR => self.op_unlink(hdr.uid, hdr.nodeid, body, true),
            FUSE_RENAME => self.op_rename(hdr.uid, hdr.nodeid, body),
            FUSE_RENAME2 => self.op_rename2(hdr.uid, hdr.nodeid, body),
            FUSE_OPEN => self.op_open(hdr.uid, hdr.nodeid, body),
            FUSE_CREATE => self.op_create(hdr.uid, hdr.nodeid, body),
            FUSE_READ => self.op_read(body),
            FUSE_WRITE => self.op_write(body),
            FUSE_FLUSH => Ok(Vec::new()),
            FUSE_RELEASE => self.op_release(body),
            FUSE_FSYNC => self.op_fsync(body, false),
            FUSE_OPENDIR => self.op_opendir(hdr.uid, hdr.nodeid, body),
            FUSE_READDIR => self.op_readdir(hdr.uid, body),
            FUSE_RELEASEDIR => self.op_releasedir(body),
            FUSE_FSYNCDIR => self.op_fsync(body, true),
            FUSE_STATFS => self.op_statfs(hdr.nodeid),
            FUSE_FALLOCATE => self.op_fallocate(body),
            FUSE_LSEEK => self.op_lseek(body),
            FUSE_IOCTL => self.op_ioctl(body),
            FUSE_SETXATTR | FUSE_REMOVEXATTR => Ok(Vec::new()),
            FUSE_GETXATTR | FUSE_LISTXATTR => Err(libc::ENODATA),
            _ => Err(libc::ENOSYS),
        }
    }

    fn get_inode(&self, nodeid: u64) -> Result<(Arc<OwnedFd>, NodeScope), i32> {
        self.inodes
            .lock()
            .unwrap()
            .get_fd_and_scope(nodeid)
            .ok_or(libc::ENOENT)
    }

    fn check_scope_access(&self, caller_uid: u32, scope: &NodeScope) -> Result<(), i32> {
        if caller_uid % AID_USER_OFFSET < AID_APP_START {
            return Ok(());
        }
        if let NodeScope::AppPkg { user_id, pkg } = scope {
            let mut pkgs = self.packages.lock().unwrap();
            match pkgs.lookup_app_id(pkg) {
                None => return Ok(()),
                Some(Some(app_id)) => {
                    let expected_uid = user_id * AID_USER_OFFSET + app_id;
                    if caller_uid == expected_uid {
                        return Ok(());
                    }
                    return Err(libc::EACCES);
                }
                Some(None) => return Err(libc::EACCES),
            }
        }
        Ok(())
    }

    fn attr_uid_for_scope(&self, scope: &NodeScope) -> u32 {
        if let NodeScope::AppPkg { user_id, pkg } = scope {
            let mut pkgs = self.packages.lock().unwrap();
            if let Some(Some(app_id)) = pkgs.lookup_app_id(pkg) {
                return user_id * AID_USER_OFFSET + app_id;
            }
        }
        EXPOSED_UID
    }

    fn valid_secs_for_scope(scope: &NodeScope) -> (u64, u64) {
        if scope.is_app_scoped() {
            (0, 0)
        } else {
            (ENTRY_VALID_SECS, ATTR_VALID_SECS)
        }
    }

    fn op_init(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (init_in, _) = read_struct::<FuseInitIn>(body).ok_or(libc::EINVAL)?;
        if init_in.major != FUSE_KERNEL_VERSION {
            return Err(libc::EPROTO);
        }
        let supported_flags =
            FUSE_ASYNC_READ | FUSE_BIG_WRITES | FUSE_ATOMIC_O_TRUNC | FUSE_DONT_MASK;
        let out = FuseInitOut {
            major: FUSE_KERNEL_VERSION,
            minor: init_in.minor.min(FUSE_KERNEL_MINOR_VERSION),
            max_readahead: init_in.max_readahead,
            flags: init_in.flags & supported_flags,
            max_background: 16,
            congestion_threshold: 12,
            max_write: FUSE_MAX_WRITE,
            time_gran: 1,
            max_pages: (FUSE_MAX_WRITE / 4096) as u16,
            map_alignment: 0,
            unused: [0; 8],
        };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_lookup(&self, caller_uid: u32, parent_id: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let name = read_cstr(body)?;
        let (parent_fd, parent_scope) = self.get_inode(parent_id)?;
        let name_str = name.to_str().map_err(|_| libc::EINVAL)?;
        let target_scope = child_scope(&parent_scope, name_str);
        self.check_scope_access(caller_uid, &target_scope)?;

        let child_fd = openat_path(parent_fd.as_raw(), name)?;
        let st = fstat_empty(child_fd.as_raw())?;
        let nodeid = self.inodes.lock().unwrap().lookup_or_insert(
            child_fd,
            st.st_dev as u64,
            st.st_ino as u64,
            target_scope.clone(),
        );
        let uid = self.attr_uid_for_scope(&target_scope);
        let (entry_valid, attr_valid) = Self::valid_secs_for_scope(&target_scope);
        let out = make_entry_out(nodeid, &st, uid, entry_valid, attr_valid);
        Ok(as_bytes(&out).to_vec())
    }

    fn op_getattr(&self, caller_uid: u32, nodeid: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let getattr_in = read_struct::<FuseGetattrIn>(body).map(|(v, _)| v);
        let (inode_fd, scope) = self.get_inode(nodeid)?;
        self.check_scope_access(caller_uid, &scope)?;
        let st = if let Some(ga) = getattr_in.filter(|ga| (ga.getattr_flags & FUSE_GETATTR_FH) != 0)
        {
            if let Some(fh_fd) = self.handles.get_file(ga.fh) {
                fstat_fd(fh_fd.as_raw())?
            } else {
                fstat_empty(inode_fd.as_raw())?
            }
        } else {
            fstat_empty(inode_fd.as_raw())?
        };
        let uid = self.attr_uid_for_scope(&scope);
        let (_, attr_valid) = Self::valid_secs_for_scope(&scope);
        let out = FuseAttrOut {
            attr_valid,
            attr_valid_nsec: 0,
            dummy: 0,
            attr: stat_to_fuse_attr_with_uid(&st, nodeid, uid),
        };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_setattr(&self, caller_uid: u32, nodeid: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (setattr_in, _) = read_struct::<FuseSetattrIn>(body).ok_or(libc::EINVAL)?;
        let (inode_fd, scope) = self.get_inode(nodeid)?;
        self.check_scope_access(caller_uid, &scope)?;

        // FATTR_MODE, FATTR_UID, and FATTR_GID are intentionally ignored (no-op success)
        // so Android chmod/chown calls on emulated storage never fail with EPERM.
        if (setattr_in.valid & FATTR_SIZE) != 0 {
            if (setattr_in.valid & FATTR_FH) != 0 {
                if let Some(file_fd) = self.handles.get_file(setattr_in.fh) {
                    ftruncate_fd(file_fd.as_raw(), setattr_in.size)?;
                } else {
                    let reopened = reopen_proc_fd(inode_fd.as_raw(), libc::O_WRONLY | libc::O_CLOEXEC)?;
                    ftruncate_fd(reopened.as_raw(), setattr_in.size)?;
                }
            } else {
                let reopened = reopen_proc_fd(inode_fd.as_raw(), libc::O_WRONLY | libc::O_CLOEXEC)?;
                ftruncate_fd(reopened.as_raw(), setattr_in.size)?;
            }
        }

        let time_mask = FATTR_ATIME | FATTR_MTIME | FATTR_ATIME_NOW | FATTR_MTIME_NOW;
        if (setattr_in.valid & time_mask) != 0 {
            let atime = if (setattr_in.valid & FATTR_ATIME_NOW) != 0 {
                libc::timespec {
                    tv_sec: 0,
                    tv_nsec: libc::UTIME_NOW,
                }
            } else if (setattr_in.valid & FATTR_ATIME) != 0 {
                libc::timespec {
                    tv_sec: setattr_in.atime as libc::time_t,
                    tv_nsec: setattr_in.atimensec as libc::c_long,
                }
            } else {
                libc::timespec {
                    tv_sec: 0,
                    tv_nsec: libc::UTIME_OMIT,
                }
            };
            let mtime = if (setattr_in.valid & FATTR_MTIME_NOW) != 0 {
                libc::timespec {
                    tv_sec: 0,
                    tv_nsec: libc::UTIME_NOW,
                }
            } else if (setattr_in.valid & FATTR_MTIME) != 0 {
                libc::timespec {
                    tv_sec: setattr_in.mtime as libc::time_t,
                    tv_nsec: setattr_in.mtimensec as libc::c_long,
                }
            } else {
                libc::timespec {
                    tv_sec: 0,
                    tv_nsec: libc::UTIME_OMIT,
                }
            };
            let times = [atime, mtime];
            let proc_path = proc_fd_cstr(inode_fd.as_raw());
            let rc = unsafe { libc::utimensat(libc::AT_FDCWD, proc_path.as_ptr(), times.as_ptr(), 0) };
            if rc != 0 {
                return Err(last_errno());
            }
        }

        let st = fstat_empty(inode_fd.as_raw())?;
        let uid = self.attr_uid_for_scope(&scope);
        let (_, attr_valid) = Self::valid_secs_for_scope(&scope);
        let out = FuseAttrOut {
            attr_valid,
            attr_valid_nsec: 0,
            dummy: 0,
            attr: stat_to_fuse_attr_with_uid(&st, nodeid, uid),
        };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_mkdir(&self, caller_uid: u32, parent_id: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (_mkdir_in, rest) = read_struct::<FuseMkdirIn>(body).ok_or(libc::EINVAL)?;
        let name = read_cstr(rest)?;
        let (parent_fd, parent_scope) = self.get_inode(parent_id)?;
        let name_str = name.to_str().map_err(|_| libc::EINVAL)?;
        let target_scope = child_scope(&parent_scope, name_str);
        self.check_scope_access(caller_uid, &parent_scope)?;
        self.check_scope_access(caller_uid, &target_scope)?;

        let rc = unsafe { libc::mkdirat(parent_fd.as_raw(), name.as_ptr(), LOWER_DIR_MODE) };
        if rc != 0 {
            return Err(last_errno());
        }
        let child_fd = openat_path(parent_fd.as_raw(), name)?;
        chown_lower_empty(child_fd.as_raw());
        let st = fstat_empty(child_fd.as_raw())?;
        let nodeid = self.inodes.lock().unwrap().lookup_or_insert(
            child_fd,
            st.st_dev as u64,
            st.st_ino as u64,
            target_scope.clone(),
        );
        let uid = self.attr_uid_for_scope(&target_scope);
        let (entry_valid, attr_valid) = Self::valid_secs_for_scope(&target_scope);
        let out = make_entry_out(nodeid, &st, uid, entry_valid, attr_valid);
        Ok(as_bytes(&out).to_vec())
    }

    fn op_unlink(
        &self,
        caller_uid: u32,
        parent_id: u64,
        body: &[u8],
        is_dir: bool,
    ) -> Result<Vec<u8>, i32> {
        let name = read_cstr(body)?;
        let (parent_fd, parent_scope) = self.get_inode(parent_id)?;
        let name_str = name.to_str().map_err(|_| libc::EINVAL)?;
        let target_scope = child_scope(&parent_scope, name_str);
        self.check_scope_access(caller_uid, &parent_scope)?;
        self.check_scope_access(caller_uid, &target_scope)?;

        let flags = if is_dir { libc::AT_REMOVEDIR } else { 0 };
        let rc = unsafe { libc::unlinkat(parent_fd.as_raw(), name.as_ptr(), flags) };
        if rc != 0 {
            return Err(last_errno());
        }
        Ok(Vec::new())
    }

    fn op_rename(&self, caller_uid: u32, old_parent_id: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (rename_in, rest) = read_struct::<FuseRenameIn>(body).ok_or(libc::EINVAL)?;
        let (old_name, rest) = read_cstr_split(rest)?;
        let new_name = read_cstr(rest)?;
        let (old_dir, old_scope) = self.get_inode(old_parent_id)?;
        let (new_dir, new_scope) = self.get_inode(rename_in.newdir)?;
        let old_name_str = old_name.to_str().map_err(|_| libc::EINVAL)?;
        let new_name_str = new_name.to_str().map_err(|_| libc::EINVAL)?;
        self.check_scope_access(caller_uid, &old_scope)?;
        self.check_scope_access(caller_uid, &child_scope(&old_scope, old_name_str))?;
        self.check_scope_access(caller_uid, &new_scope)?;
        self.check_scope_access(caller_uid, &child_scope(&new_scope, new_name_str))?;

        let rc = unsafe {
            libc::renameat(
                old_dir.as_raw(),
                old_name.as_ptr(),
                new_dir.as_raw(),
                new_name.as_ptr(),
            )
        };
        if rc != 0 {
            return Err(last_errno());
        }
        Ok(Vec::new())
    }

    fn op_rename2(&self, caller_uid: u32, old_parent_id: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (rename_in, rest) = read_struct::<FuseRename2In>(body).ok_or(libc::EINVAL)?;
        let (old_name, rest) = read_cstr_split(rest)?;
        let new_name = read_cstr(rest)?;
        let (old_dir, old_scope) = self.get_inode(old_parent_id)?;
        let (new_dir, new_scope) = self.get_inode(rename_in.newdir)?;
        let old_name_str = old_name.to_str().map_err(|_| libc::EINVAL)?;
        let new_name_str = new_name.to_str().map_err(|_| libc::EINVAL)?;
        self.check_scope_access(caller_uid, &old_scope)?;
        self.check_scope_access(caller_uid, &child_scope(&old_scope, old_name_str))?;
        self.check_scope_access(caller_uid, &new_scope)?;
        self.check_scope_access(caller_uid, &child_scope(&new_scope, new_name_str))?;

        let rc = if rename_in.flags == 0 {
            unsafe {
                libc::renameat(
                    old_dir.as_raw(),
                    old_name.as_ptr(),
                    new_dir.as_raw(),
                    new_name.as_ptr(),
                )
            }
        } else {
            unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    old_dir.as_raw(),
                    old_name.as_ptr(),
                    new_dir.as_raw(),
                    new_name.as_ptr(),
                    rename_in.flags,
                ) as libc::c_int
            }
        };
        if rc != 0 {
            return Err(last_errno());
        }
        Ok(Vec::new())
    }

    fn op_open(&self, caller_uid: u32, nodeid: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (open_in, _) = read_struct::<FuseOpenIn>(body).ok_or(libc::EINVAL)?;
        let (inode_fd, scope) = self.get_inode(nodeid)?;
        self.check_scope_access(caller_uid, &scope)?;
        let flags = sanitize_open_flags(open_in.flags);
        let opened = reopen_proc_fd(inode_fd.as_raw(), flags)?;
        let fh = self.handles.insert_file(opened);
        let out = FuseOpenOut {
            fh,
            open_flags: 0,
            padding: 0,
        };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_create(&self, caller_uid: u32, parent_id: u64, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (create_in, rest) = read_struct::<FuseCreateIn>(body).ok_or(libc::EINVAL)?;
        let name = read_cstr(rest)?;
        let (parent_fd, parent_scope) = self.get_inode(parent_id)?;
        let name_str = name.to_str().map_err(|_| libc::EINVAL)?;
        let target_scope = child_scope(&parent_scope, name_str);
        self.check_scope_access(caller_uid, &parent_scope)?;
        self.check_scope_access(caller_uid, &target_scope)?;

        let flags = ((create_in.flags as i32) & !libc::O_NOCTTY) | libc::O_CREAT | libc::O_CLOEXEC;
        let raw_fd = unsafe {
            libc::openat(
                parent_fd.as_raw(),
                name.as_ptr(),
                flags,
                LOWER_FILE_MODE as libc::c_uint,
            )
        };
        if raw_fd < 0 {
            return Err(last_errno());
        }
        let file_fd = OwnedFd(raw_fd);
        unsafe {
            let _ = libc::fchown(file_fd.as_raw(), LOWER_UID, LOWER_GID);
        }
        let st = fstat_fd(file_fd.as_raw())?;
        let path_fd = match reopen_proc_fd(file_fd.as_raw(), libc::O_PATH | libc::O_CLOEXEC) {
            Ok(fd) => fd,
            Err(_) => openat_path(parent_fd.as_raw(), name)?,
        };
        let nodeid = self.inodes.lock().unwrap().lookup_or_insert(
            path_fd,
            st.st_dev as u64,
            st.st_ino as u64,
            target_scope.clone(),
        );
        let fh = self.handles.insert_file(file_fd);
        let uid = self.attr_uid_for_scope(&target_scope);
        let (entry_valid, attr_valid) = Self::valid_secs_for_scope(&target_scope);
        let entry_out = make_entry_out(nodeid, &st, uid, entry_valid, attr_valid);
        let open_out = FuseOpenOut {
            fh,
            open_flags: 0,
            padding: 0,
        };
        let mut payload = Vec::with_capacity(size_of::<FuseEntryOut>() + size_of::<FuseOpenOut>());
        payload.extend_from_slice(as_bytes(&entry_out));
        payload.extend_from_slice(as_bytes(&open_out));
        Ok(payload)
    }

    fn op_read(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (read_in, _) = read_struct::<FuseReadIn>(body).ok_or(libc::EINVAL)?;
        let file_fd = self.handles.get_file(read_in.fh).ok_or(libc::EBADF)?;
        let size = (read_in.size as usize).min(FUSE_BUFFER_SIZE - size_of::<FuseOutHeader>());
        let mut buf = vec![0u8; size];
        let mut total = 0usize;
        while total < size {
            let rc = unsafe {
                libc::pread(
                    file_fd.as_raw(),
                    buf[total..].as_mut_ptr() as *mut libc::c_void,
                    size - total,
                    (read_in.offset + total as u64) as libc::off_t,
                )
            };
            if rc < 0 {
                let err = last_errno();
                if err == libc::EINTR {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                break;
            }
            total += rc as usize;
        }
        buf.truncate(total);
        Ok(buf)
    }

    fn op_write(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (write_in, data) = read_struct::<FuseWriteIn>(body).ok_or(libc::EINVAL)?;
        let to_write = (write_in.size as usize).min(data.len());
        let file_fd = self.handles.get_file(write_in.fh).ok_or(libc::EBADF)?;
        let mut written = 0usize;
        while written < to_write {
            let rc = unsafe {
                libc::pwrite(
                    file_fd.as_raw(),
                    data[written..to_write].as_ptr() as *const libc::c_void,
                    to_write - written,
                    (write_in.offset + written as u64) as libc::off_t,
                )
            };
            if rc < 0 {
                let err = last_errno();
                if err == libc::EINTR {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                break;
            }
            written += rc as usize;
        }
        let out = FuseWriteOut {
            size: written as u32,
            padding: 0,
        };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_release(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (rel_in, _) = read_struct::<FuseReleaseIn>(body).ok_or(libc::EINVAL)?;
        self.handles.remove_file(rel_in.fh);
        Ok(Vec::new())
    }

    fn op_fsync(&self, body: &[u8], is_dir: bool) -> Result<Vec<u8>, i32> {
        let (fsync_in, _) = read_struct::<FuseFsyncIn>(body).ok_or(libc::EINVAL)?;
        let fd = if is_dir {
            self.handles
                .get_dir(fsync_in.fh)
                .map(|d| Arc::clone(&d.fd))
                .ok_or(libc::EBADF)?
        } else {
            self.handles.get_file(fsync_in.fh).ok_or(libc::EBADF)?
        };
        let rc = unsafe {
            if (fsync_in.fsync_flags & 1) != 0 {
                libc::fdatasync(fd.as_raw())
            } else {
                libc::fsync(fd.as_raw())
            }
        };
        if rc != 0 {
            return Err(last_errno());
        }
        Ok(Vec::new())
    }

    fn op_opendir(&self, caller_uid: u32, nodeid: u64, _body: &[u8]) -> Result<Vec<u8>, i32> {
        let (inode_fd, scope) = self.get_inode(nodeid)?;
        self.check_scope_access(caller_uid, &scope)?;
        let dir_fd = reopen_proc_fd(
            inode_fd.as_raw(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )?;
        let fh = self.handles.insert_dir(dir_fd, scope);
        let out = FuseOpenOut {
            fh,
            open_flags: 0,
            padding: 0,
        };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_readdir(&self, caller_uid: u32, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (read_in, _) = read_struct::<FuseReadIn>(body).ok_or(libc::EINVAL)?;
        let dir_handle = self.handles.get_dir(read_in.fh).ok_or(libc::EBADF)?;
        let max_bytes = (read_in.size as usize).min(FUSE_BUFFER_SIZE - size_of::<FuseOutHeader>());
        let mut cache = dir_handle.entries.lock().unwrap();
        if read_in.offset == 0 || cache.is_none() {
            *cache = Some(read_all_dir_entries(dir_handle.fd.as_raw())?);
        }
        let entries = cache.as_deref().unwrap_or(&[]);
        if let NodeScope::AppDataRoot(user_id) = dir_handle.scope {
            if caller_uid % AID_USER_OFFSET >= AID_APP_START {
                let mut pkgs = self.packages.lock().unwrap();
                let filtered: Vec<CachedDirEntry> = entries
                    .iter()
                    .filter(|e| {
                        if e.name == b"." || e.name == b".." {
                            return true;
                        }
                        let Ok(name) = std::str::from_utf8(&e.name) else {
                            return false;
                        };
                        match pkgs.lookup_app_id(name) {
                            None => true,
                            Some(Some(app_id)) => caller_uid == user_id * AID_USER_OFFSET + app_id,
                            Some(None) => false,
                        }
                    })
                    .cloned()
                    .collect();
                return Ok(pack_dirents(&filtered, read_in.offset, max_bytes));
            }
        }
        Ok(pack_dirents(entries, read_in.offset, max_bytes))
    }

    fn op_releasedir(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (rel_in, _) = read_struct::<FuseReleaseIn>(body).ok_or(libc::EINVAL)?;
        self.handles.remove_dir(rel_in.fh);
        Ok(Vec::new())
    }

    fn op_statfs(&self, nodeid: u64) -> Result<Vec<u8>, i32> {
        let fd = self
            .inodes
            .lock()
            .unwrap()
            .get_fd(nodeid)
            .or_else(|| self.inodes.lock().unwrap().get_fd(FUSE_ROOT_ID))
            .ok_or(libc::ENOENT)?;
        let reopened = reopen_proc_fd(fd.as_raw(), libc::O_RDONLY | libc::O_CLOEXEC)
            .unwrap_or_else(|_| {
                let raw = unsafe { libc::fcntl(fd.as_raw(), libc::F_DUPFD_CLOEXEC, 0) };
                OwnedFd(raw)
            });
        let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::fstatvfs(reopened.as_raw(), &mut vfs) };
        if rc != 0 {
            return Err(last_errno());
        }
        let out = FuseStatfsOut {
            st: FuseKstatfs {
                blocks: vfs.f_blocks as u64,
                bfree: vfs.f_bfree as u64,
                bavail: vfs.f_bavail as u64,
                files: vfs.f_files as u64,
                ffree: vfs.f_ffree as u64,
                bsize: vfs.f_bsize as u32,
                namelen: vfs.f_namemax as u32,
                frsize: vfs.f_frsize as u32,
                padding: 0,
                spare: [0; 6],
            },
        };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_fallocate(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (falloc_in, _) = read_struct::<FuseFallocateIn>(body).ok_or(libc::EINVAL)?;
        let file_fd = self.handles.get_file(falloc_in.fh).ok_or(libc::EBADF)?;
        let rc = unsafe {
            libc::fallocate(
                file_fd.as_raw(),
                falloc_in.mode as libc::c_int,
                falloc_in.offset as libc::off_t,
                falloc_in.length as libc::off_t,
            )
        };
        if rc != 0 {
            return Err(last_errno());
        }
        Ok(Vec::new())
    }

    fn op_lseek(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        let (lseek_in, _) = read_struct::<FuseLseekIn>(body).ok_or(libc::EINVAL)?;
        let file_fd = self.handles.get_file(lseek_in.fh).ok_or(libc::EBADF)?;
        let res = unsafe {
            libc::lseek(
                file_fd.as_raw(),
                lseek_in.offset as libc::off_t,
                lseek_in.whence as libc::c_int,
            )
        };
        if res < 0 {
            return Err(last_errno());
        }
        let out = FuseLseekOut { offset: res as u64 };
        Ok(as_bytes(&out).to_vec())
    }

    fn op_ioctl(&self, body: &[u8]) -> Result<Vec<u8>, i32> {
        const FS_IOC_FSGETXATTR: u32 = 0x801c_581f;
        const FS_IOC_FSSETXATTR: u32 = 0x401c_5820;
        const FSXATTR_LEN: usize = 28;

        let (ioctl_in, rest) = read_struct::<FuseIoctlIn>(body).ok_or(libc::EINVAL)?;
        let file_fd = self.handles.get_file(ioctl_in.fh).ok_or(libc::EBADF)?;
        match ioctl_in.cmd {
            FS_IOC_FSGETXATTR => {
                let mut fsx = [0u8; FSXATTR_LEN];
                let rc = unsafe {
                    libc::ioctl(file_fd.as_raw(), FS_IOC_FSGETXATTR as _, fsx.as_mut_ptr())
                };
                if rc < 0 {
                    let err = last_errno();
                    if err != libc::ENOTTY && err != libc::EOPNOTSUPP && err != libc::EINVAL {
                        return Err(err);
                    }
                }
                let out = FuseIoctlOut {
                    result: 0,
                    flags: 0,
                    in_iovs: 0,
                    out_iovs: 0,
                };
                let mut payload = Vec::with_capacity(size_of::<FuseIoctlOut>() + FSXATTR_LEN);
                payload.extend_from_slice(as_bytes(&out));
                payload.extend_from_slice(&fsx);
                Ok(payload)
            }
            FS_IOC_FSSETXATTR => {
                if rest.len() < FSXATTR_LEN {
                    return Err(libc::EINVAL);
                }
                let rc = unsafe {
                    libc::ioctl(file_fd.as_raw(), FS_IOC_FSSETXATTR as _, rest.as_ptr())
                };
                if rc < 0 {
                    let err = last_errno();
                    if err != libc::ENOTTY
                        && err != libc::EOPNOTSUPP
                        && err != libc::EINVAL
                        && err != libc::EPERM
                    {
                        return Err(err);
                    }
                }
                let out = FuseIoctlOut {
                    result: 0,
                    flags: 0,
                    in_iovs: 0,
                    out_iovs: 0,
                };
                Ok(as_bytes(&out).to_vec())
            }
            _ => Err(libc::ENOTTY),
        }
    }
}

#[cfg(test)]
pub fn stat_to_fuse_attr(st: &libc::stat, nodeid: u64) -> FuseAttr {
    stat_to_fuse_attr_with_uid(st, nodeid, EXPOSED_UID)
}

fn stat_to_fuse_attr_with_uid(st: &libc::stat, nodeid: u64, uid: u32) -> FuseAttr {
    let ftype = (st.st_mode as u32) & (libc::S_IFMT as u32);
    let perms = match ftype {
        x if x == libc::S_IFDIR as u32 => EXPOSED_DIR_MODE,
        x if x == libc::S_IFREG as u32 => EXPOSED_FILE_MODE,
        x if x == libc::S_IFLNK as u32 => 0o777,
        _ => EXPOSED_FILE_MODE,
    };
    FuseAttr {
        ino: nodeid,
        size: st.st_size as u64,
        blocks: st.st_blocks as u64,
        atime: st.st_atime as u64,
        mtime: st.st_mtime as u64,
        ctime: st.st_ctime as u64,
        atimensec: st.st_atime_nsec as u32,
        mtimensec: st.st_mtime_nsec as u32,
        ctimensec: st.st_ctime_nsec as u32,
        mode: ftype | perms,
        nlink: st.st_nlink as u32,
        uid,
        gid: EXPOSED_GID,
        rdev: st.st_rdev as u32,
        blksize: st.st_blksize as u32,
        padding: 0,
    }
}

fn make_entry_out(
    nodeid: u64,
    st: &libc::stat,
    uid: u32,
    entry_valid: u64,
    attr_valid: u64,
) -> FuseEntryOut {
    FuseEntryOut {
        nodeid,
        generation: 0,
        entry_valid,
        attr_valid,
        entry_valid_nsec: 0,
        attr_valid_nsec: 0,
        attr: stat_to_fuse_attr_with_uid(st, nodeid, uid),
    }
}

fn pack_dirents(entries: &[CachedDirEntry], offset: u64, max_bytes: usize) -> Vec<u8> {
    let start = offset as usize;
    if start >= entries.len() || max_bytes == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (idx, entry) in entries.iter().enumerate().skip(start) {
        let entry_len = fuse_dirent_align(size_of::<FuseDirent>() + entry.name.len());
        if out.len() + entry_len > max_bytes {
            break;
        }
        let dirent = FuseDirent {
            ino: entry.ino,
            off: (idx + 1) as u64,
            namelen: entry.name.len() as u32,
            typ: entry.typ,
        };
        out.extend_from_slice(as_bytes(&dirent));
        out.extend_from_slice(&entry.name);
        let pad = entry_len - (size_of::<FuseDirent>() + entry.name.len());
        if pad > 0 {
            out.extend(std::iter::repeat_n(0u8, pad));
        }
    }
    out
}

fn read_all_dir_entries(dir_fd: RawFd) -> Result<Vec<CachedDirEntry>, i32> {
    let dup_fd = unsafe { libc::fcntl(dir_fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(last_errno());
    }
    let dir = unsafe { libc::fdopendir(dup_fd) };
    if dir.is_null() {
        let err = last_errno();
        unsafe {
            libc::close(dup_fd);
        }
        return Err(err);
    }
    unsafe {
        libc::rewinddir(dir);
    }
    let mut entries = Vec::new();
    loop {
        unsafe {
            *errno_ptr() = 0;
        }
        let dent = unsafe { libc::readdir(dir) };
        if dent.is_null() {
            let err = last_errno();
            unsafe {
                libc::closedir(dir);
            }
            if err != 0 {
                return Err(err);
            }
            break;
        }
        let d = unsafe { &*dent };
        let name = unsafe { CStr::from_ptr(d.d_name.as_ptr()) }.to_bytes().to_vec();
        entries.push(CachedDirEntry {
            ino: d.d_ino as u64,
            typ: d.d_type as u32,
            name,
        });
    }
    Ok(entries)
}

fn sanitize_open_flags(flags: u32) -> i32 {
    let mut f = (flags as i32) & !(libc::O_CREAT | libc::O_EXCL | libc::O_NOCTTY);
    f |= libc::O_CLOEXEC;
    f
}

fn openat_path(dir_fd: RawFd, name: &CStr) -> Result<OwnedFd, i32> {
    let fd = unsafe {
        libc::openat(
            dir_fd,
            name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(last_errno());
    }
    Ok(OwnedFd(fd))
}

fn proc_fd_cstr(fd: RawFd) -> CString {
    CString::new(format!("/proc/self/fd/{fd}")).expect("fd digits have no NUL")
}

fn reopen_proc_fd(fd: RawFd, flags: i32) -> Result<OwnedFd, i32> {
    let path = proc_fd_cstr(fd);
    let reopened = unsafe { libc::open(path.as_ptr(), flags) };
    if reopened < 0 {
        return Err(last_errno());
    }
    Ok(OwnedFd(reopened))
}

fn fstat_empty(fd: RawFd) -> Result<libc::stat, i32> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let empty = c"";
    let rc = unsafe {
        libc::fstatat(
            fd,
            empty.as_ptr(),
            &mut st,
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(last_errno());
    }
    Ok(st)
}

fn fstat_fd(fd: RawFd) -> Result<libc::stat, i32> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::fstat(fd, &mut st) };
    if rc != 0 {
        return Err(last_errno());
    }
    Ok(st)
}

fn ftruncate_fd(fd: RawFd, size: u64) -> Result<(), i32> {
    let rc = unsafe { libc::ftruncate(fd, size as libc::off_t) };
    if rc != 0 {
        return Err(last_errno());
    }
    Ok(())
}

fn chown_lower_empty(fd: RawFd) {
    let empty = c"";
    unsafe {
        let _ = libc::fchownat(
            fd,
            empty.as_ptr(),
            LOWER_UID,
            LOWER_GID,
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
        );
    }
}

fn read_cstr(bytes: &[u8]) -> Result<&CStr, i32> {
    CStr::from_bytes_until_nul(bytes).map_err(|_| libc::EINVAL)
}

fn read_cstr_split(bytes: &[u8]) -> Result<(&CStr, &[u8]), i32> {
    let cstr = CStr::from_bytes_until_nul(bytes).map_err(|_| libc::EINVAL)?;
    let consumed = cstr.to_bytes_with_nul().len();
    Ok((cstr, &bytes[consumed..]))
}

fn reply_ok(unique: u64, payload: &[u8]) -> Vec<u8> {
    let hdr = FuseOutHeader {
        len: (size_of::<FuseOutHeader>() + payload.len()) as u32,
        error: 0,
        unique,
    };
    let mut out = Vec::with_capacity(hdr.len as usize);
    out.extend_from_slice(as_bytes(&hdr));
    out.extend_from_slice(payload);
    out
}

fn reply_err(unique: u64, errno: i32) -> Vec<u8> {
    let hdr = FuseOutHeader {
        len: size_of::<FuseOutHeader>() as u32,
        error: -errno.abs(),
        unique,
    };
    as_bytes(&hdr).to_vec()
}

fn last_errno() -> i32 {
    unsafe { *errno_ptr() }
}

#[cfg(target_os = "android")]
unsafe fn errno_ptr() -> *mut libc::c_int {
    libc::__errno()
}

#[cfg(not(target_os = "android"))]
unsafe fn errno_ptr() -> *mut libc::c_int {
    libc::__errno_location()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_dir_and_file_ownership_and_modes() {
        let mut dir_st: libc::stat = unsafe { std::mem::zeroed() };
        dir_st.st_mode = (libc::S_IFDIR as libc::mode_t) | 0o2770;
        dir_st.st_uid = 1023;
        dir_st.st_gid = 1015;
        dir_st.st_nlink = 3;
        let dir_attr = stat_to_fuse_attr(&dir_st, 42);
        assert_eq!(dir_attr.ino, 42);
        assert_eq!(dir_attr.uid, 0);
        assert_eq!(dir_attr.gid, 9997);
        assert_eq!(dir_attr.mode, (libc::S_IFDIR as u32) | 0o771);

        let mut file_st: libc::stat = unsafe { std::mem::zeroed() };
        file_st.st_mode = (libc::S_IFREG as libc::mode_t) | 0o600;
        file_st.st_uid = 1023;
        file_st.st_gid = 1015;
        file_st.st_size = 1234;
        let file_attr = stat_to_fuse_attr(&file_st, 99);
        assert_eq!(file_attr.ino, 99);
        assert_eq!(file_attr.uid, 0);
        assert_eq!(file_attr.gid, 9997);
        assert_eq!(file_attr.mode, (libc::S_IFREG as u32) | 0o660);
        assert_eq!(file_attr.size, 1234);
    }

    #[test]
    fn packs_dirents_with_alignment_and_offset() {
        let entries = vec![
            CachedDirEntry {
                ino: 1,
                typ: libc::DT_DIR as u32,
                name: b".".to_vec(),
            },
            CachedDirEntry {
                ino: 1,
                typ: libc::DT_DIR as u32,
                name: b"..".to_vec(),
            },
            CachedDirEntry {
                ino: 10,
                typ: libc::DT_REG as u32,
                name: b"hello.m4a".to_vec(),
            },
        ];
        // Each entry is 24 + namelen aligned to 8:
        // "." -> 32 bytes, ".." -> 32 bytes, "hello.m4a" (9) -> 40 bytes.
        let first_two = pack_dirents(&entries, 0, 64);
        assert_eq!(first_two.len(), 64);
        let (d0, rest) = read_struct::<FuseDirent>(&first_two).unwrap();
        assert_eq!(d0.off, 1);
        assert_eq!(d0.namelen, 1);
        assert_eq!(&rest[..1], b".");

        let (d1, _) = read_struct::<FuseDirent>(&first_two[32..]).unwrap();
        assert_eq!(d1.off, 2);
        assert_eq!(d1.namelen, 2);

        let third = pack_dirents(&entries, 2, 1024);
        assert_eq!(third.len(), 40);
        let (d2, rest2) = read_struct::<FuseDirent>(&third).unwrap();
        assert_eq!(d2.ino, 10);
        assert_eq!(d2.off, 3);
        assert_eq!(d2.namelen, 9);
        assert_eq!(&rest2[..9], b"hello.m4a");

        assert!(pack_dirents(&entries, 3, 1024).is_empty());
    }

    #[test]
    fn inode_table_refcounts_and_pins_root() {
        let root_raw = unsafe { libc::open(c"/tmp".as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        assert!(root_raw >= 0);
        let mut table = InodeTable::new(OwnedFd(root_raw), 1, 1);
        table.forget(FUSE_ROOT_ID, 100);
        assert!(table.get_fd(FUSE_ROOT_ID).is_some());

        let fd1 = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        let fd2 = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        assert!(fd1 >= 0 && fd2 >= 0);

        let id_a = table.lookup_or_insert(OwnedFd(fd1), 2, 200, NodeScope::Shared);
        let id_b = table.lookup_or_insert(OwnedFd(fd2), 2, 200, NodeScope::Shared);
        assert_eq!(id_a, id_b);
        assert_eq!(table.by_id.get(&id_a).unwrap().lookup_count, 2);

        table.forget(id_a, 1);
        assert!(table.get_fd(id_a).is_some());

        table.forget(id_a, 1);
        assert!(table.get_fd(id_a).is_none());
        assert!(!table.by_dev_ino.contains_key(&(2, 200)));
    }

    #[test]
    fn parses_packages_list_and_tracks_child_scopes() {
        let content = "\
com.example.a 10103 0 /data/user/0/com.example.a default:targetSdkVersion=35 none 0 0 1 @null
com.example.b 10104 1 /data/user/0/com.example.b default:targetSdkVersion=35 none 0 0 1 @null
";
        let map = parse_packages_list(content);
        assert_eq!(map.get("com.example.a"), Some(&10103));
        assert_eq!(map.get("com.example.b"), Some(&10104));

        let user0 = child_scope(&NodeScope::Root, "0");
        assert_eq!(user0, NodeScope::User(0));
        let android = child_scope(&user0, "Android");
        assert_eq!(android, NodeScope::Android(0));
        let data_root = child_scope(&android, "data");
        assert_eq!(data_root, NodeScope::AppDataRoot(0));
        let obb_root = child_scope(&android, "obb");
        assert_eq!(obb_root, NodeScope::AppDataRoot(0));

        let pkg_a = child_scope(&data_root, "com.example.a");
        assert_eq!(
            pkg_a,
            NodeScope::AppPkg {
                user_id: 0,
                pkg: Arc::from("com.example.a")
            }
        );
        let nested = child_scope(&pkg_a, "files");
        assert_eq!(nested, pkg_a);

        assert_eq!(child_scope(&user0, "DCIM"), NodeScope::Shared);
        assert_eq!(child_scope(&android, "media"), NodeScope::Shared);
    }

    #[test]
    fn enforces_package_uid_isolation_on_app_data_and_obb() {
        let dir = std::env::temp_dir().join(format!(
            "ssal-fuse-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let media = dir.join("media");
        let sys = dir.join("system");
        fs::create_dir_all(&media).unwrap();
        fs::create_dir_all(&sys).unwrap();
        fs::write(
            sys.join("packages.list"),
            "com.example.a 10103 0 /data/user/0/com.example.a default:targetSdkVersion=35 none 0 0 1 @null\n\
             com.example.b 10104 0 /data/user/0/com.example.b default:targetSdkVersion=35 none 0 0 1 @null\n",
        )
        .unwrap();

        let media_cstr = CString::new(media.as_os_str().as_bytes()).unwrap();
        let fs = PassthroughFs::open_root(&media_cstr, false).unwrap();

        let pkg_a_u0 = NodeScope::AppPkg {
            user_id: 0,
            pkg: Arc::from("com.example.a"),
        };
        let pkg_unknown = NodeScope::AppPkg {
            user_id: 0,
            pkg: Arc::from("com.example.unknown"),
        };
        let pkg_a_u10 = NodeScope::AppPkg {
            user_id: 10,
            pkg: Arc::from("com.example.a"),
        };

        // Matching UID succeeds; different app UID or unknown pkg fails with EACCES.
        assert_eq!(fs.check_scope_access(10103, &pkg_a_u0), Ok(()));
        assert_eq!(fs.check_scope_access(10104, &pkg_a_u0), Err(libc::EACCES));
        assert_eq!(fs.check_scope_access(10104, &pkg_unknown), Err(libc::EACCES));

        // Privileged / shell UIDs always pass.
        for priv_uid in [0, 1000, 1023, 2000, 10 * AID_USER_OFFSET + 2000] {
            assert_eq!(fs.check_scope_access(priv_uid, &pkg_a_u0), Ok(()));
        }

        // Multi-user isolation: user 10 app cannot access user 0 app dir, but can access user 10.
        assert_eq!(
            fs.check_scope_access(10 * AID_USER_OFFSET + 10103, &pkg_a_u0),
            Err(libc::EACCES)
        );
        assert_eq!(
            fs.check_scope_access(10 * AID_USER_OFFSET + 10103, &pkg_a_u10),
            Ok(())
        );

        let _ = fs::remove_dir_all(&dir);
    }
}

use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use crate::presenter::dup_fd;

pub const MAGIC: [u8; 4] = *b"SRLS";
pub const SIZE: usize = 16;
const MAX_PENDING: usize = 16;

// Qualcomm's independent userspace fences can complete out of presentation order.
#[repr(C)]
#[derive(Default)]
struct SyncSource {
    id: u32,
    padding: [u32; 3],
}

#[repr(C)]
struct SourceFence {
    id: u32,
    fd: i32,
    padding: [u32; 4],
}

const fn ioctl_rw(group: u32, number: u32, size: usize) -> libc::c_ulong {
    (0xc000_0000 | ((size as u32) << 16) | (group << 8) | number) as libc::c_ulong
}

const CREATE: libc::c_ulong = ioctl_rw(9, 0x40, size_of::<SyncSource>());
const DESTROY: libc::c_ulong = ioctl_rw(9, 0x41, size_of::<SyncSource>());
const CREATE_FENCE: libc::c_ulong = ioctl_rw(9, 0x42, size_of::<SourceFence>());
const SIGNAL_FENCE: libc::c_ulong = ioctl_rw(9, 0x43, size_of::<SourceFence>());
const FILE_INFO: libc::c_ulong = ioctl_rw(b'>' as u32, 4, 56);

pub struct Tracker {
    device: OwnedFd,
    source: SyncSource,
    next: u64,
    pending: BTreeMap<u64, (i32, OwnedFd, Option<OwnedFd>)>,
}

impl Tracker {
    pub fn open() -> io::Result<Self> {
        let device = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kgsl-3d0")?
            .into();
        let mut source = SyncSource::default();
        let device: OwnedFd = device;
        if unsafe { libc::ioctl(device.as_raw_fd(), CREATE as _, &mut source) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            device,
            source,
            next: 0,
            pending: BTreeMap::new(),
        })
    }

    pub fn reserve(&mut self, slot: i32, acquire: Option<&OwnedFd>) -> io::Result<(u64, OwnedFd)> {
        if self.pending.len() >= MAX_PENDING {
            return Err(io::Error::other(
                "too many client targets without a release",
            ));
        }
        let acquire = acquire.map(OwnedFd::try_clone).transpose()?;
        let mut req = SourceFence {
            id: self.source.id,
            fd: -1,
            padding: [0; 4],
        };
        if unsafe { libc::ioctl(self.device.as_raw_fd(), CREATE_FENCE as _, &mut req) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if req.fd < 0 {
            return Err(io::Error::other("KGSL returned no fence"));
        }
        let fence = unsafe { OwnedFd::from_raw_fd(req.fd) };
        let exported = dup_fd(req.fd).ok_or_else(io::Error::last_os_error);
        if exported.is_err() {
            self.signal(&fence)?;
        }
        let exported = exported?;
        self.next += 1;
        self.pending.insert(self.next, (slot, fence, acquire));
        Ok((self.next, exported))
    }

    pub fn matches(&self, seq: u64, slot: i32) -> bool {
        self.pending
            .get(&seq)
            .is_some_and(|(expected, _, _)| *expected == slot)
    }

    pub fn acquire_for(&self, seq: u64, slot: i32) -> Option<Option<OwnedFd>> {
        self.matches(seq, slot).then_some(())?;
        self.pending[&seq]
            .2
            .as_ref()
            .map(OwnedFd::try_clone)
            .transpose()
            .ok()
    }

    pub fn complete(&mut self, seq: u64, slot: i32) -> io::Result<()> {
        if self.matches(seq, slot) {
            self.signal(&self.pending[&seq].1)?;
            self.pending.remove(&seq);
        }
        Ok(())
    }

    fn signal(&self, fence: &OwnedFd) -> io::Result<()> {
        let mut req = SourceFence {
            id: self.source.id,
            fd: fence.as_raw_fd(),
            padding: [0; 4],
        };
        if unsafe { libc::ioctl(self.device.as_raw_fd(), SIGNAL_FENCE as _, &mut req) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        unsafe { libc::ioctl(self.device.as_raw_fd(), DESTROY as _, &mut self.source) };
    }
}

pub fn packet_id(packet: &[u8]) -> Option<(u64, i32)> {
    let packet: &[u8; SIZE] = packet.try_into().ok()?;
    if packet[..4] != MAGIC {
        return None;
    }
    let seq = u64::from_le_bytes(packet[8..].try_into().unwrap());
    let slot = i32::from_le_bytes(packet[4..8].try_into().unwrap());
    (seq != 0 && slot >= 0).then_some((seq, slot))
}

pub fn fence_status(fd: &OwnedFd) -> io::Result<i32> {
    // Keep the sync_file_info argument aligned for its trailing __u64 field.
    let mut info = [0u64; 7];
    if unsafe { libc::ioctl(fd.as_raw_fd(), FILE_INFO as _, info.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info[4] as i32)
}

pub fn recv(fd: i32, bytes: &mut [u8]) -> io::Result<Option<(usize, Vec<OwnedFd>)>> {
    let mut iov = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    let mut control = [0usize; 8];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(&control) as _;
    let n = loop {
        let n = unsafe { libc::recvmsg(fd, &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if n >= 0 {
            break n as usize;
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINTR) {
            return Err(err);
        }
    };
    let mut fds = Vec::new();
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let size = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let data = libc::CMSG_DATA(cmsg).cast::<i32>();
                for i in 0..size / size_of::<i32>() {
                    fds.push(OwnedFd::from_raw_fd(data.add(i).read_unaligned()));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }
    if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
        return Ok(None);
    }
    Ok(Some((n, fds)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_identifies_the_exact_frame() {
        let mut packet = [0; SIZE];
        packet[..4].copy_from_slice(&MAGIC);
        packet[4..8].copy_from_slice(&3i32.to_le_bytes());
        packet[8..].copy_from_slice(&1234u64.to_le_bytes());
        assert_eq!(packet_id(&packet), Some((1234, 3)));
        assert_eq!(packet_id(&packet[..15]), None);
        packet[8..].fill(0);
        assert_eq!(packet_id(&packet), None);
    }

    #[cfg(target_os = "android")]
    #[test]
    #[ignore = "requires an Android device with the KGSL syncsource API"]
    fn kgsl_proxy_fences_complete_independently() {
        let mut tracker = Tracker::open().expect("open KGSL syncsource");
        let (first, first_fence) = tracker.reserve(0, None).unwrap();
        let (second, second_fence) = tracker.reserve(1, Some(&first_fence)).unwrap();
        assert_eq!(fence_status(&first_fence).unwrap(), 0);
        assert_eq!(
            fence_status(&tracker.acquire_for(second, 1).unwrap().unwrap()).unwrap(),
            0,
        );
        tracker.complete(second, 0).unwrap();
        assert_eq!(fence_status(&second_fence).unwrap(), 0);
        tracker.complete(second, 1).unwrap();
        assert_eq!(fence_status(&second_fence).unwrap(), 1);
        assert_eq!(fence_status(&first_fence).unwrap(), 0);
        tracker.complete(first, 0).unwrap();
        assert_eq!(fence_status(&first_fence).unwrap(), 1);
    }
}

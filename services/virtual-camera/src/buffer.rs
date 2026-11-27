//! Buffer locking, I420 plane copying, and JPEG/CameraBlob encoding.

use std::ffi::c_void;
use std::io;
use std::ptr;
use std::sync::OnceLock;

const ABUFFER_FORMAT_R8G8B8A8_UNORM: u32 = 1;
const ABUFFER_FORMAT_R8G8B8X8_UNORM: u32 = 2;
const ABUFFER_FORMAT_Y8CB8CR8_420: u32 = 0x23;
const ABUFFER_USAGE_CPU_WRITE_OFTEN: u64 = 0x30;
const CREATE_FROM_HANDLE_METHOD_CLONE: i32 = 1;
const CAMERA_BLOB_ID_JPEG: u16 = 0x00FF;
const QTI_GRALLOC_MAGIC: i32 = 0x676d736d; // 'msmg'

#[repr(C)]
struct NativeHandleHeader {
    version: i32,
    num_fds: i32,
    num_ints: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AHardwareBufferDesc {
    width: u32,
    height: u32,
    layers: u32,
    format: u32,
    usage: u64,
    stride: u32,
    rfu0: u32,
    rfu1: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ARect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AHardwareBufferPlane {
    data: *mut c_void,
    pixel_stride: u32,
    row_stride: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AHardwareBufferPlanes {
    plane_count: u32,
    planes: [AHardwareBufferPlane; 4],
}

type FnCreateFromHandle = unsafe extern "C" fn(
    desc: *const AHardwareBufferDesc,
    handle: *const c_void,
    method: i32,
    out_buffer: *mut *mut c_void,
) -> i32;
type FnLock = unsafe extern "C" fn(
    buffer: *mut c_void,
    usage: u64,
    fence: i32,
    rect: *const ARect,
    out_virtual_address: *mut *mut c_void,
) -> i32;
type FnLockPlanes = unsafe extern "C" fn(
    buffer: *mut c_void,
    usage: u64,
    fence: i32,
    rect: *const ARect,
    out_planes: *mut AHardwareBufferPlanes,
) -> i32;
type FnUnlock = unsafe extern "C" fn(buffer: *mut c_void, fence: *mut i32) -> i32;
type FnRelease = unsafe extern "C" fn(buffer: *mut c_void);

struct NativeWindowApi {
    create_from_handle: FnCreateFromHandle,
    lock: FnLock,
    lock_planes: FnLockPlanes,
    unlock: FnUnlock,
    release: FnRelease,
}

unsafe impl Send for NativeWindowApi {}
unsafe impl Sync for NativeWindowApi {}

fn native_window_api() -> Option<&'static NativeWindowApi> {
    static API: OnceLock<Option<NativeWindowApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let lib = libc::dlopen(c"libnativewindow.so".as_ptr(), libc::RTLD_NOW);
        if lib.is_null() {
            return None;
        }
        let create = libc::dlsym(lib, c"AHardwareBuffer_createFromHandle".as_ptr());
        let lock = libc::dlsym(lib, c"AHardwareBuffer_lock".as_ptr());
        let lock_planes = libc::dlsym(lib, c"AHardwareBuffer_lockPlanes".as_ptr());
        let unlock = libc::dlsym(lib, c"AHardwareBuffer_unlock".as_ptr());
        let release = libc::dlsym(lib, c"AHardwareBuffer_release".as_ptr());
        if create.is_null()
            || lock.is_null()
            || lock_planes.is_null()
            || unlock.is_null()
            || release.is_null()
        {
            return None;
        }
        Some(NativeWindowApi {
            create_from_handle: std::mem::transmute::<*mut c_void, FnCreateFromHandle>(create),
            lock: std::mem::transmute::<*mut c_void, FnLock>(lock),
            lock_planes: std::mem::transmute::<*mut c_void, FnLockPlanes>(lock_planes),
            unlock: std::mem::transmute::<*mut c_void, FnUnlock>(unlock),
            release: std::mem::transmute::<*mut c_void, FnRelease>(release),
        })
    })
    .as_ref()
}

fn qti_handle_info(ints: &[i32]) -> Option<(u32, u32)> {
    if ints.len() >= 7 && ints[0] == QTI_GRALLOC_MAGIC {
        let aligned_w = (ints[4] as u32).max(1);
        let format = ints[6] as u32;
        Some((aligned_w, format))
    } else {
        None
    }
}

pub fn write_rgba_to_stream_buffer(
    fds: &[i32],
    ints: &[i32],
    dst_w: u32,
    dst_h: u32,
    src_i420: &[u8],
    src_w: u32,
    src_h: u32,
) -> io::Result<()> {
    let needed = (src_w as usize) * (src_h as usize) * 3 / 2;
    if src_w == 0 || src_h == 0 || src_i420.len() < needed {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid source I420 frame",
        ));
    }

    let (stride_px, ahb_format) = match qti_handle_info(ints) {
        Some((aligned_w, fmt @ (ABUFFER_FORMAT_R8G8B8A8_UNORM | ABUFFER_FORMAT_R8G8B8X8_UNORM))) => {
            (aligned_w.max(dst_w), fmt)
        }
        Some((aligned_w, _)) => (aligned_w.max(dst_w), ABUFFER_FORMAT_R8G8B8A8_UNORM),
        None => (dst_w, ABUFFER_FORMAT_R8G8B8A8_UNORM),
    };

    if let Some(api) = native_window_api() {
        let mut raw_handle = vec![0i32; 3 + fds.len() + ints.len()];
        raw_handle[0] = std::mem::size_of::<NativeHandleHeader>() as i32;
        raw_handle[1] = fds.len() as i32;
        raw_handle[2] = ints.len() as i32;
        for (i, &fd) in fds.iter().enumerate() {
            raw_handle[3 + i] = fd;
        }
        for (i, &val) in ints.iter().enumerate() {
            raw_handle[3 + fds.len() + i] = val;
        }

        let desc = AHardwareBufferDesc {
            width: dst_w,
            height: dst_h,
            layers: 1,
            format: ahb_format,
            usage: ABUFFER_USAGE_CPU_WRITE_OFTEN,
            stride: stride_px,
            rfu0: 0,
            rfu1: 0,
        };
        let mut ahb: *mut c_void = ptr::null_mut();
        let rc = unsafe {
            (api.create_from_handle)(
                &desc,
                raw_handle.as_ptr().cast(),
                CREATE_FROM_HANDLE_METHOD_CLONE,
                &mut ahb,
            )
        };
        if rc == 0 && !ahb.is_null() {
            let mut vaddr: *mut c_void = ptr::null_mut();
            let lock_rc = unsafe {
                (api.lock)(
                    ahb,
                    ABUFFER_USAGE_CPU_WRITE_OFTEN,
                    -1,
                    ptr::null(),
                    &mut vaddr,
                )
            };
            if lock_rc == 0 && !vaddr.is_null() {
                unsafe {
                    copy_i420_to_rgba(
                        src_i420,
                        src_w as usize,
                        src_h as usize,
                        dst_w as usize,
                        dst_h as usize,
                        vaddr.cast::<u8>(),
                        (stride_px as usize) * 4,
                    );
                    (api.unlock)(ahb, ptr::null_mut());
                    (api.release)(ahb);
                }
                return Ok(());
            }
            unsafe {
                (api.release)(ahb);
            }
        }
    }

    let Some(&fd) = fds.first() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing stream buffer fd",
        ));
    };
    let row_stride_bytes = (stride_px as usize) * 4;
    let dst_size = row_stride_bytes * (dst_h as usize);
    let map_len = map_fd_len(fd, dst_size)?;
    let ptr = unsafe {
        libc::mmap(
            ptr::null_mut(),
            map_len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        copy_i420_to_rgba(
            src_i420,
            src_w as usize,
            src_h as usize,
            dst_w as usize,
            dst_h as usize,
            ptr.cast::<u8>(),
            row_stride_bytes,
        );
        libc::munmap(ptr, map_len);
    }
    Ok(())
}

pub fn write_yuv_to_stream_buffer(
    fds: &[i32],
    ints: &[i32],
    dst_w: u32,
    dst_h: u32,
    src_i420: &[u8],
    src_w: u32,
    src_h: u32,
) -> io::Result<()> {
    if let Some((_, fmt)) = qti_handle_info(ints) {
        if fmt == ABUFFER_FORMAT_R8G8B8A8_UNORM || fmt == ABUFFER_FORMAT_R8G8B8X8_UNORM {
            return write_rgba_to_stream_buffer(fds, ints, dst_w, dst_h, src_i420, src_w, src_h);
        }
    }

    let needed = (src_w as usize) * (src_h as usize) * 3 / 2;
    if src_w == 0 || src_h == 0 || src_i420.len() < needed {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid source I420 frame",
        ));
    }

    let stride_px = qti_handle_info(ints)
        .map(|(aligned_w, _)| aligned_w.max(dst_w))
        .unwrap_or(dst_w);

    if let Some(api) = native_window_api() {
        let mut raw_handle = vec![0i32; 3 + fds.len() + ints.len()];
        raw_handle[0] = std::mem::size_of::<NativeHandleHeader>() as i32;
        raw_handle[1] = fds.len() as i32;
        raw_handle[2] = ints.len() as i32;
        for (i, &fd) in fds.iter().enumerate() {
            raw_handle[3 + i] = fd;
        }
        for (i, &val) in ints.iter().enumerate() {
            raw_handle[3 + fds.len() + i] = val;
        }

        let desc = AHardwareBufferDesc {
            width: dst_w,
            height: dst_h,
            layers: 1,
            format: ABUFFER_FORMAT_Y8CB8CR8_420,
            usage: ABUFFER_USAGE_CPU_WRITE_OFTEN,
            stride: stride_px,
            rfu0: 0,
            rfu1: 0,
        };
        let mut ahb: *mut c_void = ptr::null_mut();
        let rc = unsafe {
            (api.create_from_handle)(
                &desc,
                raw_handle.as_ptr().cast(),
                CREATE_FROM_HANDLE_METHOD_CLONE,
                &mut ahb,
            )
        };
        if rc == 0 && !ahb.is_null() {
            let mut planes = AHardwareBufferPlanes {
                plane_count: 0,
                planes: [AHardwareBufferPlane {
                    data: ptr::null_mut(),
                    pixel_stride: 0,
                    row_stride: 0,
                }; 4],
            };
            let lock_rc = unsafe {
                (api.lock_planes)(
                    ahb,
                    ABUFFER_USAGE_CPU_WRITE_OFTEN,
                    -1,
                    ptr::null(),
                    &mut planes,
                )
            };
            if lock_rc == 0 && planes.plane_count >= 3 {
                unsafe {
                    copy_i420_to_planes(
                        src_i420,
                        src_w as usize,
                        src_h as usize,
                        dst_w as usize,
                        dst_h as usize,
                        &planes.planes[0],
                        &planes.planes[1],
                        &planes.planes[2],
                    );
                    (api.unlock)(ahb, ptr::null_mut());
                    (api.release)(ahb);
                }
                return Ok(());
            }
            unsafe {
                (api.release)(ahb);
            }
        }
    }

    // Fallback: direct mmap of first FD as contiguous I420
    let Some(&fd) = fds.first() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing stream buffer fd",
        ));
    };
    let dst_size = (dst_w as usize) * (dst_h as usize) * 3 / 2;
    let map_len = map_fd_len(fd, dst_size)?;
    let ptr = unsafe {
        libc::mmap(
            ptr::null_mut(),
            map_len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), map_len) };
    let y_size = (dst_w as usize) * (dst_h as usize);
    let uv_size = y_size / 4;
    let p_y = AHardwareBufferPlane {
        data: dst.as_mut_ptr().cast(),
        pixel_stride: 1,
        row_stride: dst_w,
    };
    let p_u = AHardwareBufferPlane {
        data: dst[y_size..].as_mut_ptr().cast(),
        pixel_stride: 1,
        row_stride: dst_w / 2,
    };
    let p_v = AHardwareBufferPlane {
        data: dst[y_size + uv_size..].as_mut_ptr().cast(),
        pixel_stride: 1,
        row_stride: dst_w / 2,
    };
    unsafe {
        copy_i420_to_planes(
            src_i420,
            src_w as usize,
            src_h as usize,
            dst_w as usize,
            dst_h as usize,
            &p_y,
            &p_u,
            &p_v,
        );
        libc::munmap(ptr, map_len);
    }
    Ok(())
}

unsafe fn copy_i420_to_planes(
    src_i420: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    y_plane: &AHardwareBufferPlane,
    u_plane: &AHardwareBufferPlane,
    v_plane: &AHardwareBufferPlane,
) {
    let src_y = &src_i420[..src_w * src_h];
    let src_u = &src_i420[src_w * src_h..src_w * src_h + (src_w / 2) * (src_h / 2)];
    let src_v = &src_i420[src_w * src_h + (src_w / 2) * (src_h / 2)..];

    let y_dst = y_plane.data.cast::<u8>();
    let y_rs = y_plane.row_stride as usize;
    let y_ps = y_plane.pixel_stride.max(1) as usize;
    for r in 0..dst_h {
        let sr = (r * src_h) / dst_h;
        let row_src = &src_y[sr * src_w..];
        let row_dst = y_dst.add(r * y_rs);
        if src_w == dst_w && y_ps == 1 {
            ptr::copy_nonoverlapping(row_src.as_ptr(), row_dst, dst_w);
        } else {
            for c in 0..dst_w {
                let sc = (c * src_w) / dst_w;
                *row_dst.add(c * y_ps) = row_src[sc];
            }
        }
    }

    let cw = dst_w / 2;
    let ch = dst_h / 2;
    let scw = src_w / 2;
    let sch = src_h / 2;
    let u_dst = u_plane.data.cast::<u8>();
    let u_rs = u_plane.row_stride as usize;
    let u_ps = u_plane.pixel_stride.max(1) as usize;
    let v_dst = v_plane.data.cast::<u8>();
    let v_rs = v_plane.row_stride as usize;
    let v_ps = v_plane.pixel_stride.max(1) as usize;

    for r in 0..ch {
        let sr = (r * sch) / ch.max(1);
        let u_row_src = &src_u[sr * scw..];
        let v_row_src = &src_v[sr * scw..];
        let u_row_dst = u_dst.add(r * u_rs);
        let v_row_dst = v_dst.add(r * v_rs);
        for c in 0..cw {
            let sc = (c * scw) / cw.max(1);
            *u_row_dst.add(c * u_ps) = u_row_src[sc];
            *v_row_dst.add(c * v_ps) = v_row_src[sc];
        }
    }
}

unsafe fn copy_i420_to_rgba(
    src_i420: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    dst_rgba: *mut u8,
    dst_row_stride_bytes: usize,
) {
    let src_y = &src_i420[..src_w * src_h];
    let src_u = &src_i420[src_w * src_h..src_w * src_h + (src_w / 2) * (src_h / 2)];
    let src_v = &src_i420[src_w * src_h + (src_w / 2) * (src_h / 2)..];
    let scw = src_w / 2;

    for r in 0..dst_h {
        let sr = (r * src_h) / dst_h;
        let uv_r = sr / 2;
        let y_row = &src_y[sr * src_w..];
        let u_row = &src_u[uv_r * scw..];
        let v_row = &src_v[uv_r * scw..];
        let dst_row = dst_rgba.add(r * dst_row_stride_bytes);
        for c in 0..dst_w {
            let sc = (c * src_w) / dst_w;
            let uv_c = sc / 2;
            let y = y_row[sc] as i32;
            let u = u_row[uv_c] as i32 - 128;
            let v = v_row[uv_c] as i32 - 128;
            let c_val = y - 16;
            let r_val = ((298 * c_val + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            let g_val = ((298 * c_val - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            let b_val = ((298 * c_val + 516 * u + 128) >> 8).clamp(0, 255) as u8;
            let px = dst_row.add(c * 4);
            *px = r_val;
            *px.add(1) = g_val;
            *px.add(2) = b_val;
            *px.add(3) = 255;
        }
    }
}

pub fn encode_i420_to_jpeg(src_i420: &[u8], width: u32, height: u32, quality: u8) -> io::Result<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || src_i420.len() < w * h * 3 / 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid I420 input for JPEG",
        ));
    }
    let y_plane = &src_i420[..w * h];
    let u_plane = &src_i420[w * h..w * h + (w / 2) * (h / 2)];
    let v_plane = &src_i420[w * h + (w / 2) * (h / 2)..];

    // Pack YCbCr interleaved for jpeg-encoder
    let mut ycbcr = Vec::with_capacity(w * h * 3);
    for r in 0..h {
        let uv_r = r / 2;
        for c in 0..w {
            let uv_c = c / 2;
            ycbcr.push(y_plane[r * w + c]);
            ycbcr.push(u_plane[uv_r * (w / 2) + uv_c]);
            ycbcr.push(v_plane[uv_r * (w / 2) + uv_c]);
        }
    }

    let mut jpeg = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut jpeg, quality);
    encoder
        .encode(&ycbcr, width as u16, height as u16, jpeg_encoder::ColorType::Ycbcr)
        .map_err(|e| io::Error::other(format!("jpeg encode error: {e}")))?;
    Ok(jpeg)
}

pub fn write_camera_blob_trailer(buf: &mut [u8], jpeg_len: usize) -> io::Result<()> {
    if buf.len() < jpeg_len + 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "BLOB buffer too small for JPEG + CameraBlob trailer",
        ));
    }
    let trailer_off = buf.len() - 8;
    // struct CameraBlob { uint16_t blob_id; uint32_t blob_size; } -> 2 bytes + 2 pad + 4 bytes = 8 bytes
    buf[trailer_off..trailer_off + 2].copy_from_slice(&CAMERA_BLOB_ID_JPEG.to_le_bytes());
    buf[trailer_off + 2..trailer_off + 4].copy_from_slice(&0u16.to_le_bytes());
    buf[trailer_off + 4..trailer_off + 8].copy_from_slice(&(jpeg_len as u32).to_le_bytes());
    Ok(())
}

pub fn write_jpeg_to_stream_buffer(
    fds: &[i32],
    src_i420: &[u8],
    src_w: u32,
    src_h: u32,
) -> io::Result<()> {
    let Some(&fd) = fds.first() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing BLOB stream buffer fd",
        ));
    };
    let jpeg = encode_i420_to_jpeg(src_i420, src_w, src_h, 85)?;
    let map_len = map_fd_len(fd, jpeg.len() + 8)?;
    let ptr = unsafe {
        libc::mmap(
            ptr::null_mut(),
            map_len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), map_len) };
    let res = if dst.len() >= jpeg.len() + 8 {
        dst[..jpeg.len()].copy_from_slice(&jpeg);
        write_camera_blob_trailer(dst, jpeg.len())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "mapped BLOB buffer smaller than JPEG",
        ))
    };
    unsafe {
        libc::munmap(ptr, map_len);
    }
    res
}

fn map_fd_len(fd: i32, min_bytes: usize) -> io::Result<usize> {
    let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::fstat(fd, &mut st) } == 0 && st.st_size > 0 {
        Ok(st.st_size as usize)
    } else {
        Ok(min_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_i420_produces_valid_jpeg_markers() {
        let w = 16;
        let h = 16;
        let mut i420 = vec![128u8; w * h * 3 / 2];
        i420[..w * h].fill(200);
        let jpeg = encode_i420_to_jpeg(&i420, w as u32, h as u32, 85).unwrap();
        assert!(jpeg.len() > 16);
        assert_eq!(&jpeg[0..2], &[0xFF, 0xD8]); // SOI
        assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9]); // EOI
    }

    #[test]
    fn camera_blob_trailer_is_at_buffer_end() {
        let mut buf = vec![0u8; 1024];
        write_camera_blob_trailer(&mut buf, 500).unwrap();
        assert_eq!(u16::from_le_bytes(buf[1016..1018].try_into().unwrap()), 0x00FF);
        assert_eq!(u32::from_le_bytes(buf[1020..1024].try_into().unwrap()), 500);
    }
}

//! Vendor-independent buffer importing, Graphics Mapper locking, I420 conversion, and JPEG/CameraBlob encoding.

use std::ffi::c_void;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::sync::OnceLock;

const ABUFFER_FORMAT_R8G8B8A8_UNORM: u32 = 1;
const ABUFFER_FORMAT_R8G8B8X8_UNORM: u32 = 2;
const ABUFFER_FORMAT_BLOB: i32 = 0x21;
const ABUFFER_FORMAT_Y8CB8CR8_420: u32 = 0x23;
const HAL_PIXEL_FORMAT_NV21: i32 = 0x11;
const HAL_PIXEL_FORMAT_YV12: i32 = 0x32315659;

const DRM_FORMAT_ABGR8888: u32 = 0x34324241; // 'AB24'
const DRM_FORMAT_XBGR8888: u32 = 0x34324258; // 'XB24'
const DRM_FORMAT_NV12: u32 = 0x3231564E; // 'NV12'
const DRM_FORMAT_NV21: u32 = 0x3132564E; // 'NV21'
const DRM_FORMAT_YUV420: u32 = 0x32315559; // 'YU12'
const DRM_FORMAT_YVU420: u32 = 0x32315659; // 'YV12'

const ABUFFER_USAGE_CPU_WRITE_OFTEN: u64 = 0x30;
const CREATE_FROM_HANDLE_METHOD_CLONE: i32 = 1;
const CAMERA_BLOB_ID_JPEG: u16 = 0x00FF;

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
struct AndroidYCbCr {
    y: *mut c_void,
    cb: *mut c_void,
    cr: *mut c_void,
    ystride: usize,
    cstride: usize,
    chroma_step: usize,
    reserved: [u32; 8],
}

#[derive(Clone, Copy)]
struct PlaneView {
    data: *mut c_void,
    pixel_stride: u32,
    row_stride: u32,
}

type FnIsSupported = unsafe extern "C" fn(desc: *const AHardwareBufferDesc) -> i32;
type FnCreateFromHandle = unsafe extern "C" fn(
    desc: *const AHardwareBufferDesc,
    handle: *const c_void,
    method: i32,
    out_buffer: *mut *mut c_void,
) -> i32;
type FnLockAndGetInfo = unsafe extern "C" fn(
    buffer: *mut c_void,
    usage: u64,
    fence: i32,
    rect: *const ARect,
    out_virtual_address: *mut *mut c_void,
    out_bytes_per_pixel: *mut i32,
    out_bytes_per_stride: *mut i32,
) -> i32;
type FnAhbUnlock = unsafe extern "C" fn(buffer: *mut c_void, fence: *mut i32) -> i32;
type FnAhbRelease = unsafe extern "C" fn(buffer: *mut c_void);

struct NativeWindowApi {
    is_supported: FnIsSupported,
    create_from_handle: FnCreateFromHandle,
    lock_and_get_info: Option<FnLockAndGetInfo>,
    unlock: FnAhbUnlock,
    release: FnAhbRelease,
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
        let is_supported = libc::dlsym(lib, c"AHardwareBuffer_isSupported".as_ptr());
        let create = libc::dlsym(lib, c"AHardwareBuffer_createFromHandle".as_ptr());
        let lock_and_get_info = libc::dlsym(lib, c"AHardwareBuffer_lockAndGetInfo".as_ptr());
        let unlock = libc::dlsym(lib, c"AHardwareBuffer_unlock".as_ptr());
        let release = libc::dlsym(lib, c"AHardwareBuffer_release".as_ptr());
        if is_supported.is_null() || create.is_null() || unlock.is_null() || release.is_null() {
            return None;
        }
        Some(NativeWindowApi {
            is_supported: std::mem::transmute::<*mut c_void, FnIsSupported>(is_supported),
            create_from_handle: std::mem::transmute::<*mut c_void, FnCreateFromHandle>(create),
            lock_and_get_info: if lock_and_get_info.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut c_void, FnLockAndGetInfo>(
                    lock_and_get_info,
                ))
            },
            unlock: std::mem::transmute::<*mut c_void, FnAhbUnlock>(unlock),
            release: std::mem::transmute::<*mut c_void, FnAhbRelease>(release),
        })
    })
    .as_ref()
}

type FnGetInstance = unsafe extern "C" fn() -> *mut c_void;
type FnImportBufferNoValidate = unsafe extern "C" fn(
    this: *mut c_void,
    raw_handle: *const c_void,
    out_handle: *mut *const c_void,
) -> i32;
type FnFreeBuffer = unsafe extern "C" fn(this: *mut c_void, handle: *const c_void) -> i32;
type FnLockAsync = unsafe extern "C" fn(
    this: *mut c_void,
    handle: *const c_void,
    producer_usage: u64,
    consumer_usage: u64,
    bounds: *const ARect,
    vaddr: *mut *mut c_void,
    fence_fd: i32,
) -> i32;
type FnLockAsyncYCbCr = unsafe extern "C" fn(
    this: *mut c_void,
    handle: *const c_void,
    usage: u32,
    bounds: *const ARect,
    ycbcr: *mut AndroidYCbCr,
    fence_fd: i32,
) -> i32;
type FnMapperUnlock =
    unsafe extern "C" fn(this: *mut c_void, handle: *const c_void, out_fence: *mut i32) -> i32;
type FnQueryU64 =
    unsafe extern "C" fn(this: *mut c_void, handle: *const c_void, out_val: *mut u64) -> i32;
type FnQueryI32 =
    unsafe extern "C" fn(this: *mut c_void, handle: *const c_void, out_val: *mut i32) -> i32;
type FnQueryU32 =
    unsafe extern "C" fn(this: *mut c_void, handle: *const c_void, out_val: *mut u32) -> i32;

struct GraphicBufferMapperApi {
    instance: *mut c_void,
    import_buffer_no_validate: FnImportBufferNoValidate,
    free_buffer: FnFreeBuffer,
    lock_async: FnLockAsync,
    lock_async_ycbcr: FnLockAsyncYCbCr,
    unlock: FnMapperUnlock,
    get_width: Option<FnQueryU64>,
    get_height: Option<FnQueryU64>,
    get_usage: Option<FnQueryU64>,
    get_allocation_size: Option<FnQueryU64>,
    get_pixel_format_requested: Option<FnQueryI32>,
    get_pixel_format_fourcc: Option<FnQueryU32>,
    get_pixel_format_modifier: Option<FnQueryU64>,
}

unsafe impl Send for GraphicBufferMapperApi {}
unsafe impl Sync for GraphicBufferMapperApi {}

unsafe fn opt_sym<T>(lib: *mut c_void, name: &std::ffi::CStr) -> Option<T> {
    let ptr = libc::dlsym(lib, name.as_ptr());
    if ptr.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&ptr))
    }
}

fn mapper_api() -> Option<&'static GraphicBufferMapperApi> {
    static API: OnceLock<Option<GraphicBufferMapperApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let lib = libc::dlopen(c"libui.so".as_ptr(), libc::RTLD_NOW);
        if lib.is_null() {
            return None;
        }

        let mut instance: *mut c_void = ptr::null_mut();
        let get_instance = libc::dlsym(
            lib,
            c"_ZN7android9SingletonINS_19GraphicBufferMapperEE11getInstanceEv".as_ptr(),
        );
        if !get_instance.is_null() {
            let f = std::mem::transmute::<*mut c_void, FnGetInstance>(get_instance);
            instance = f();
        }
        if instance.is_null() {
            let s_inst_ptr = libc::dlsym(
                lib,
                c"_ZN7android9SingletonINS_19GraphicBufferMapperEE9sInstanceE".as_ptr(),
            );
            if !s_inst_ptr.is_null() {
                let slot = s_inst_ptr.cast::<*mut c_void>();
                if (*slot).is_null() {
                    if let Some(nw) = native_window_api() {
                        let dummy = AHardwareBufferDesc {
                            width: 1,
                            height: 1,
                            layers: 1,
                            format: ABUFFER_FORMAT_R8G8B8A8_UNORM,
                            usage: ABUFFER_USAGE_CPU_WRITE_OFTEN,
                            stride: 1,
                            rfu0: 0,
                            rfu1: 0,
                        };
                        let _ = (nw.is_supported)(&dummy);
                    }
                }
                instance = *slot;
            }
        }
        if instance.is_null() {
            eprintln!("virtual-camera: GraphicBufferMapper singleton is null");
            return None;
        }
        eprintln!("virtual-camera: GraphicBufferMapper initialized");

        let import_sym = libc::dlsym(
            lib,
            c"_ZN7android19GraphicBufferMapper22importBufferNoValidateEPK13native_handlePS3_"
                .as_ptr(),
        );
        let free_sym = libc::dlsym(
            lib,
            c"_ZN7android19GraphicBufferMapper10freeBufferEPK13native_handle".as_ptr(),
        );
        let lock_async_sym = libc::dlsym(
            lib,
            c"_ZN7android19GraphicBufferMapper9lockAsyncEPK13native_handlemmRKNS_4RectEPPvi"
                .as_ptr(),
        );
        let lock_ycbcr_sym = libc::dlsym(
            lib,
            c"_ZN7android19GraphicBufferMapper14lockAsyncYCbCrEPK13native_handlejRKNS_4RectEP13android_ycbcri"
                .as_ptr(),
        );
        let unlock_sym = libc::dlsym(
            lib,
            c"_ZN7android19GraphicBufferMapper6unlockEPK13native_handlePNS_4base14unique_fd_implINS4_13DefaultCloserEEE"
                .as_ptr(),
        );

        if import_sym.is_null()
            || free_sym.is_null()
            || lock_async_sym.is_null()
            || lock_ycbcr_sym.is_null()
            || unlock_sym.is_null()
        {
            eprintln!("virtual-camera: missing required GraphicBufferMapper symbols in libui.so");
            return None;
        }

        Some(GraphicBufferMapperApi {
            instance,
            import_buffer_no_validate: std::mem::transmute::<*mut c_void, FnImportBufferNoValidate>(
                import_sym,
            ),
            free_buffer: std::mem::transmute::<*mut c_void, FnFreeBuffer>(free_sym),
            lock_async: std::mem::transmute::<*mut c_void, FnLockAsync>(lock_async_sym),
            lock_async_ycbcr: std::mem::transmute::<*mut c_void, FnLockAsyncYCbCr>(lock_ycbcr_sym),
            unlock: std::mem::transmute::<*mut c_void, FnMapperUnlock>(unlock_sym),
            get_width: opt_sym(
                lib,
                c"_ZN7android19GraphicBufferMapper8getWidthEPK13native_handlePm",
            ),
            get_height: opt_sym(
                lib,
                c"_ZN7android19GraphicBufferMapper9getHeightEPK13native_handlePm",
            ),
            get_usage: opt_sym(
                lib,
                c"_ZN7android19GraphicBufferMapper8getUsageEPK13native_handlePm",
            ),
            get_allocation_size: opt_sym(
                lib,
                c"_ZN7android19GraphicBufferMapper17getAllocationSizeEPK13native_handlePm",
            ),
            get_pixel_format_requested: opt_sym(
                lib,
                c"_ZN7android19GraphicBufferMapper23getPixelFormatRequestedEPK13native_handlePNS_8hardware8graphics6common4V1_211PixelFormatE",
            ),
            get_pixel_format_fourcc: opt_sym(
                lib,
                c"_ZN7android19GraphicBufferMapper20getPixelFormatFourCCEPK13native_handlePj",
            ),
            get_pixel_format_modifier: opt_sym(
                lib,
                c"_ZN7android19GraphicBufferMapper22getPixelFormatModifierEPK13native_handlePm",
            ),
        })
    })
    .as_ref()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Blob,
    Rgba,
    Yuv420,
}

#[derive(Clone, Copy, Debug)]
pub struct BufferMetadata {
    pub width: u32,
    pub height: u32,
    pub requested_format: i32,
    pub fourcc: u32,
    pub modifier: u64,
    pub usage: u64,
    pub allocation_size: u64,
    pub kind: BufferKind,
}

pub fn classify_buffer_kind(
    stream_format: i32,
    requested_format: i32,
    fourcc: u32,
) -> BufferKind {
    if stream_format == ABUFFER_FORMAT_BLOB || requested_format == ABUFFER_FORMAT_BLOB {
        return BufferKind::Blob;
    }
    match fourcc {
        DRM_FORMAT_ABGR8888 | DRM_FORMAT_XBGR8888 => return BufferKind::Rgba,
        DRM_FORMAT_NV12 | DRM_FORMAT_NV21 | DRM_FORMAT_YUV420 | DRM_FORMAT_YVU420 => {
            return BufferKind::Yuv420;
        }
        _ => {}
    }
    match requested_format {
        1 | 2 => BufferKind::Rgba,
        0x23 | HAL_PIXEL_FORMAT_NV21 | HAL_PIXEL_FORMAT_YV12 => BufferKind::Yuv420,
        _ => match stream_format {
            1 | 2 => BufferKind::Rgba,
            _ => BufferKind::Yuv420,
        },
    }
}

pub fn sync_wait(fd: i32, timeout_ms: i32) {
    if fd < 0 {
        return;
    }
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        break;
    }
}

fn take_fence(fence_fd: i32) -> Option<OwnedFd> {
    if fence_fd >= 0 {
        Some(unsafe { OwnedFd::from_raw_fd(fence_fd) })
    } else {
        None
    }
}

pub struct ImportedBuffer {
    imported_handle: *const c_void,
    ahb: *mut c_void,
    pub meta: BufferMetadata,
}

unsafe impl Send for ImportedBuffer {}

impl Drop for ImportedBuffer {
    fn drop(&mut self) {
        if !self.ahb.is_null() {
            if let Some(nw) = native_window_api() {
                unsafe {
                    (nw.release)(self.ahb);
                }
            }
            self.ahb = ptr::null_mut();
        }
        if !self.imported_handle.is_null() {
            if let Some(mapper) = mapper_api() {
                unsafe {
                    let _ = (mapper.free_buffer)(mapper.instance, self.imported_handle);
                }
            }
            self.imported_handle = ptr::null();
        }
    }
}

impl ImportedBuffer {
    pub fn import(
        fds: &[i32],
        ints: &[i32],
        stream_w: u32,
        stream_h: u32,
        stream_format: i32,
    ) -> io::Result<Self> {
        let mapper = mapper_api().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "GraphicBufferMapper unavailable in libui.so",
            )
        })?;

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

        let mut imported_handle: *const c_void = ptr::null();
        let rc = unsafe {
            (mapper.import_buffer_no_validate)(
                mapper.instance,
                raw_handle.as_ptr().cast(),
                &mut imported_handle,
            )
        };
        if rc != 0 || imported_handle.is_null() {
            return Err(io::Error::other(format!(
                "GraphicBufferMapper::importBufferNoValidate failed rc={rc}"
            )));
        }

        let mut width_u64 = 0u64;
        let width = if let Some(f) = mapper.get_width {
            if unsafe { f(mapper.instance, imported_handle, &mut width_u64) } == 0 && width_u64 > 0
            {
                width_u64 as u32
            } else {
                stream_w
            }
        } else {
            stream_w
        };

        let mut height_u64 = 0u64;
        let height = if let Some(f) = mapper.get_height {
            if unsafe { f(mapper.instance, imported_handle, &mut height_u64) } == 0
                && height_u64 > 0
            {
                height_u64 as u32
            } else {
                stream_h
            }
        } else {
            stream_h
        };

        let mut usage = 0u64;
        if let Some(f) = mapper.get_usage {
            let mut val = 0u64;
            if unsafe { f(mapper.instance, imported_handle, &mut val) } == 0 {
                usage = val;
            }
        }

        let mut allocation_size = 0u64;
        if let Some(f) = mapper.get_allocation_size {
            let mut val = 0u64;
            if unsafe { f(mapper.instance, imported_handle, &mut val) } == 0 {
                allocation_size = val;
            }
        }

        let mut requested_format = stream_format;
        if let Some(f) = mapper.get_pixel_format_requested {
            let mut val = 0i32;
            if unsafe { f(mapper.instance, imported_handle, &mut val) } == 0 && val != 0 {
                requested_format = val;
            }
        }

        let mut fourcc = 0u32;
        if let Some(f) = mapper.get_pixel_format_fourcc {
            let mut val = 0u32;
            if unsafe { f(mapper.instance, imported_handle, &mut val) } == 0 {
                fourcc = val;
            }
        }

        let mut modifier = 0u64;
        if let Some(f) = mapper.get_pixel_format_modifier {
            let mut val = 0u64;
            if unsafe { f(mapper.instance, imported_handle, &mut val) } == 0 {
                modifier = val;
            }
        }

        let kind = classify_buffer_kind(stream_format, requested_format, fourcc);
        if modifier != 0 {
            eprintln!(
                "virtual-camera: warning non-zero pixel format modifier=0x{modifier:x} fourcc=0x{fourcc:x}"
            );
        }

        let mut ahb: *mut c_void = ptr::null_mut();
        if kind == BufferKind::Rgba {
            if let Some(nw) = native_window_api() {
                let ahb_fmt = if requested_format == 2 || fourcc == DRM_FORMAT_XBGR8888 {
                    ABUFFER_FORMAT_R8G8B8X8_UNORM
                } else {
                    ABUFFER_FORMAT_R8G8B8A8_UNORM
                };
                let desc = AHardwareBufferDesc {
                    width,
                    height,
                    layers: 1,
                    format: ahb_fmt,
                    usage: ABUFFER_USAGE_CPU_WRITE_OFTEN,
                    stride: width,
                    rfu0: 0,
                    rfu1: 0,
                };
                let mut out_ahb: *mut c_void = ptr::null_mut();
                let ahb_rc = unsafe {
                    (nw.create_from_handle)(
                        &desc,
                        imported_handle,
                        CREATE_FROM_HANDLE_METHOD_CLONE,
                        &mut out_ahb,
                    )
                };
                if ahb_rc == 0 && !out_ahb.is_null() {
                    ahb = out_ahb;
                }
            }
        }

        let meta = BufferMetadata {
            width,
            height,
            requested_format,
            fourcc,
            modifier,
            usage,
            allocation_size,
            kind,
        };

        eprintln!(
            "virtual-camera: imported buffer {}x{} req_fmt={} fourcc=0x{:x} modifier=0x{:x} alloc_size={} kind={:?} has_ahb={}",
            meta.width,
            meta.height,
            meta.requested_format,
            meta.fourcc,
            meta.modifier,
            meta.allocation_size,
            meta.kind,
            !ahb.is_null()
        );

        Ok(Self {
            imported_handle,
            ahb,
            meta,
        })
    }

    fn write_blob_jpeg(
        &self,
        mapper: &GraphicBufferMapperApi,
        jpeg: &[u8],
        stream_buffer_size: usize,
    ) -> io::Result<Option<OwnedFd>> {
        let alloc_sz = self.meta.allocation_size as usize;
        let effective_size = match (stream_buffer_size > 0, alloc_sz > 0) {
            (true, true) => stream_buffer_size.min(alloc_sz),
            (true, false) => stream_buffer_size,
            (false, true) => alloc_sz,
            (false, false) => self.meta.width as usize,
        };
        if effective_size < jpeg.len() + 8 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "BLOB buffer size {effective_size} too small for JPEG ({}) + trailer",
                    jpeg.len()
                ),
            ));
        }
        let rect = ARect {
            left: 0,
            top: 0,
            right: effective_size as i32,
            bottom: 1,
        };
        let mut vaddr: *mut c_void = ptr::null_mut();
        let rc = unsafe {
            (mapper.lock_async)(
                mapper.instance,
                self.imported_handle,
                ABUFFER_USAGE_CPU_WRITE_OFTEN,
                0,
                &rect,
                &mut vaddr,
                -1,
            )
        };
        if rc != 0 || vaddr.is_null() {
            return Err(io::Error::other(format!(
                "GraphicBufferMapper::lockAsync(BLOB) failed rc={rc}"
            )));
        }
        let dst = unsafe { std::slice::from_raw_parts_mut(vaddr.cast::<u8>(), effective_size) };
        dst[..jpeg.len()].copy_from_slice(jpeg);
        let trailer_res = write_camera_blob_trailer(dst, jpeg.len());
        let mut release_fence: i32 = -1;
        let unlock_rc = unsafe {
            (mapper.unlock)(mapper.instance, self.imported_handle, &mut release_fence)
        };
        if unlock_rc != 0 {
            if let Some(f) = take_fence(release_fence) {
                drop(f);
            }
            return Err(io::Error::other(format!(
                "GraphicBufferMapper::unlock(BLOB) failed rc={unlock_rc}"
            )));
        }
        trailer_res?;
        Ok(take_fence(release_fence))
    }

    pub fn write_jpeg_bytes(
        &self,
        jpeg: &[u8],
        stream_buffer_size: usize,
        acquire_fence: Option<OwnedFd>,
    ) -> io::Result<Option<OwnedFd>> {
        if let Some(f) = acquire_fence {
            sync_wait(f.as_raw_fd(), 1000);
            drop(f);
        }
        if self.meta.kind != BufferKind::Blob {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "write_jpeg_bytes called on non-BLOB buffer",
            ));
        }
        let mapper = mapper_api().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "GraphicBufferMapper unavailable",
            )
        })?;
        self.write_blob_jpeg(mapper, jpeg, stream_buffer_size)
    }

    pub fn write_i420(
        &self,
        src_i420: &[u8],
        src_w: u32,
        src_h: u32,
        stream_w: u32,
        stream_h: u32,
        stream_buffer_size: usize,
        acquire_fence: Option<OwnedFd>,
    ) -> io::Result<Option<OwnedFd>> {
        if let Some(f) = acquire_fence {
            sync_wait(f.as_raw_fd(), 1000);
            drop(f);
        }

        let needed = (src_w as usize) * (src_h as usize) * 3 / 2;
        if src_w == 0 || src_h == 0 || src_i420.len() < needed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid source I420 frame",
            ));
        }

        let mapper = mapper_api().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "GraphicBufferMapper unavailable",
            )
        })?;

        match self.meta.kind {
            BufferKind::Blob => {
                let dst_w = if stream_w > 0 { stream_w } else { src_w };
                let dst_h = if stream_h > 0 { stream_h } else { src_h };
                let jpeg = encode_i420_to_jpeg_cropped(src_i420, src_w, src_h, dst_w, dst_h, 85)?;
                self.write_blob_jpeg(mapper, &jpeg, stream_buffer_size)
            }
            BufferKind::Rgba => {
                let dst_w = self.meta.width.max(1);
                let dst_h = self.meta.height.max(1);
                let rect = ARect {
                    left: 0,
                    top: 0,
                    right: dst_w as i32,
                    bottom: dst_h as i32,
                };

                if !self.ahb.is_null() {
                    if let Some(nw) = native_window_api() {
                        if let Some(lock_info) = nw.lock_and_get_info {
                            let mut vaddr: *mut c_void = ptr::null_mut();
                            let mut bpp: i32 = 0;
                            let mut bytes_per_stride: i32 = 0;
                            let rc = unsafe {
                                lock_info(
                                    self.ahb,
                                    ABUFFER_USAGE_CPU_WRITE_OFTEN,
                                    -1,
                                    &rect,
                                    &mut vaddr,
                                    &mut bpp,
                                    &mut bytes_per_stride,
                                )
                            };
                            if rc == 0 && !vaddr.is_null() {
                                let min_stride = (dst_w as usize) * 4;
                                let row_stride = if bytes_per_stride >= min_stride as i32 {
                                    bytes_per_stride as usize
                                } else {
                                    min_stride
                                };
                                unsafe {
                                    copy_i420_to_rgba(
                                        src_i420,
                                        src_w as usize,
                                        src_h as usize,
                                        dst_w as usize,
                                        dst_h as usize,
                                        vaddr.cast::<u8>(),
                                        row_stride,
                                    );
                                }
                                let mut release_fence: i32 = -1;
                                let unlock_rc = unsafe { (nw.unlock)(self.ahb, &mut release_fence) };
                                if unlock_rc != 0 {
                                    if let Some(f) = take_fence(release_fence) {
                                        drop(f);
                                    }
                                    return Err(io::Error::other(format!(
                                        "AHardwareBuffer_unlock failed rc={unlock_rc}"
                                    )));
                                }
                                return Ok(take_fence(release_fence));
                            }
                        }
                    }
                }

                let mut vaddr: *mut c_void = ptr::null_mut();
                let rc = unsafe {
                    (mapper.lock_async)(
                        mapper.instance,
                        self.imported_handle,
                        ABUFFER_USAGE_CPU_WRITE_OFTEN,
                        0,
                        &rect,
                        &mut vaddr,
                        -1,
                    )
                };
                if rc != 0 || vaddr.is_null() {
                    return Err(io::Error::other(format!(
                        "GraphicBufferMapper::lockAsync(RGBA) failed rc={rc}"
                    )));
                }
                let min_stride = (dst_w as usize) * 4;
                let row_stride = if self.meta.allocation_size > 0
                    && dst_h > 0
                    && (self.meta.allocation_size % (dst_h as u64)) == 0
                {
                    let derived = (self.meta.allocation_size / (dst_h as u64)) as usize & !3;
                    derived.max(min_stride)
                } else {
                    min_stride
                };
                unsafe {
                    copy_i420_to_rgba(
                        src_i420,
                        src_w as usize,
                        src_h as usize,
                        dst_w as usize,
                        dst_h as usize,
                        vaddr.cast::<u8>(),
                        row_stride,
                    );
                }
                let mut release_fence: i32 = -1;
                let unlock_rc = unsafe {
                    (mapper.unlock)(mapper.instance, self.imported_handle, &mut release_fence)
                };
                if unlock_rc != 0 {
                    if let Some(f) = take_fence(release_fence) {
                        drop(f);
                    }
                    return Err(io::Error::other(format!(
                        "GraphicBufferMapper::unlock(RGBA) failed rc={unlock_rc}"
                    )));
                }
                Ok(take_fence(release_fence))
            }
            BufferKind::Yuv420 => {
                let dst_w = self.meta.width.max(1);
                let dst_h = self.meta.height.max(1);
                let rect = ARect {
                    left: 0,
                    top: 0,
                    right: dst_w as i32,
                    bottom: dst_h as i32,
                };
                let mut ycbcr = AndroidYCbCr {
                    y: ptr::null_mut(),
                    cb: ptr::null_mut(),
                    cr: ptr::null_mut(),
                    ystride: 0,
                    cstride: 0,
                    chroma_step: 0,
                    reserved: [0; 8],
                };
                let rc = unsafe {
                    (mapper.lock_async_ycbcr)(
                        mapper.instance,
                        self.imported_handle,
                        ABUFFER_USAGE_CPU_WRITE_OFTEN as u32,
                        &rect,
                        &mut ycbcr,
                        -1,
                    )
                };
                if rc != 0 || ycbcr.y.is_null() || ycbcr.cb.is_null() || ycbcr.cr.is_null() {
                    return Err(io::Error::other(format!(
                        "GraphicBufferMapper::lockAsyncYCbCr failed rc={rc}"
                    )));
                }
                let y_plane = PlaneView {
                    data: ycbcr.y,
                    pixel_stride: 1,
                    row_stride: ycbcr.ystride as u32,
                };
                let chroma_step = (ycbcr.chroma_step.max(1)) as u32;
                let u_plane = PlaneView {
                    data: ycbcr.cb,
                    pixel_stride: chroma_step,
                    row_stride: ycbcr.cstride as u32,
                };
                let v_plane = PlaneView {
                    data: ycbcr.cr,
                    pixel_stride: chroma_step,
                    row_stride: ycbcr.cstride as u32,
                };
                unsafe {
                    copy_i420_to_planes(
                        src_i420,
                        src_w as usize,
                        src_h as usize,
                        dst_w as usize,
                        dst_h as usize,
                        &y_plane,
                        &u_plane,
                        &v_plane,
                    );
                }
                let mut release_fence: i32 = -1;
                let unlock_rc = unsafe {
                    (mapper.unlock)(mapper.instance, self.imported_handle, &mut release_fence)
                };
                if unlock_rc != 0 {
                    if let Some(f) = take_fence(release_fence) {
                        drop(f);
                    }
                    return Err(io::Error::other(format!(
                        "GraphicBufferMapper::unlock(YUV) failed rc={unlock_rc}"
                    )));
                }
                Ok(take_fence(release_fence))
            }
        }
    }
}

/// Compute an even-aligned center-crop `(crop_x, crop_y, crop_w, crop_h)` within
/// `src_w x src_h` matching the aspect ratio of `dst_w x dst_h`.
fn compute_center_crop(
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> (usize, usize, usize, usize) {
    let lhs = (src_w as u64) * (dst_h as u64);
    let rhs = (dst_w as u64) * (src_h as u64);
    if lhs == rhs || src_w < 2 || src_h < 2 || dst_w == 0 || dst_h == 0 {
        return (0, 0, src_w, src_h);
    }
    if lhs > rhs {
        let mut crop_w = (((src_h as u64) * (dst_w as u64)) / (dst_h as u64)) as usize;
        crop_w = (crop_w & !1).clamp(2, src_w);
        let crop_x = ((src_w - crop_w) / 2) & !1;
        (crop_x, 0, crop_w, src_h)
    } else {
        let mut crop_h = (((src_w as u64) * (dst_h as u64)) / (dst_w as u64)) as usize;
        crop_h = (crop_h & !1).clamp(2, src_h);
        let crop_y = ((src_h - crop_h) / 2) & !1;
        (0, crop_y, src_w, crop_h)
    }
}

unsafe fn copy_i420_to_planes(
    src_i420: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    y_plane: &PlaneView,
    u_plane: &PlaneView,
    v_plane: &PlaneView,
) {
    let src_y = &src_i420[..src_w * src_h];
    let src_u = &src_i420[src_w * src_h..src_w * src_h + (src_w / 2) * (src_h / 2)];
    let src_v = &src_i420[src_w * src_h + (src_w / 2) * (src_h / 2)..];
    let (crop_x, crop_y, crop_w, crop_h) = compute_center_crop(src_w, src_h, dst_w, dst_h);

    let y_dst = y_plane.data.cast::<u8>();
    let y_rs = y_plane.row_stride as usize;
    let y_ps = y_plane.pixel_stride.max(1) as usize;
    for r in 0..dst_h {
        let sr = crop_y + (r * crop_h) / dst_h;
        let row_src = &src_y[sr * src_w + crop_x..];
        let row_dst = y_dst.add(r * y_rs);
        if crop_w == dst_w && y_ps == 1 {
            ptr::copy_nonoverlapping(row_src.as_ptr(), row_dst, dst_w);
        } else {
            for c in 0..dst_w {
                let sc = (c * crop_w) / dst_w;
                *row_dst.add(c * y_ps) = row_src[sc];
            }
        }
    }

    let cw = dst_w / 2;
    let ch = dst_h / 2;
    let scw = src_w / 2;
    let cx = crop_x / 2;
    let cy = crop_y / 2;
    let ccw = (crop_w / 2).max(1);
    let cch = (crop_h / 2).max(1);
    let u_dst = u_plane.data.cast::<u8>();
    let u_rs = u_plane.row_stride as usize;
    let u_ps = u_plane.pixel_stride.max(1) as usize;
    let v_dst = v_plane.data.cast::<u8>();
    let v_rs = v_plane.row_stride as usize;
    let v_ps = v_plane.pixel_stride.max(1) as usize;

    for r in 0..ch {
        let sr = cy + (r * cch) / ch.max(1);
        let u_row_src = &src_u[sr * scw + cx..];
        let v_row_src = &src_v[sr * scw + cx..];
        let u_row_dst = u_dst.add(r * u_rs);
        let v_row_dst = v_dst.add(r * v_rs);
        for c in 0..cw {
            let sc = (c * ccw) / cw.max(1);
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
    let (crop_x, crop_y, crop_w, crop_h) = compute_center_crop(src_w, src_h, dst_w, dst_h);

    for r in 0..dst_h {
        let sr = crop_y + (r * crop_h) / dst_h;
        let uv_r = sr / 2;
        let y_row = &src_y[sr * src_w..];
        let u_row = &src_u[uv_r * scw..];
        let v_row = &src_v[uv_r * scw..];
        let dst_row = dst_rgba.add(r * dst_row_stride_bytes);
        for c in 0..dst_w {
            let sc = crop_x + (c * crop_w) / dst_w;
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
    encode_i420_to_jpeg_cropped(src_i420, width, height, width, height, quality)
}

pub fn encode_i420_to_jpeg_cropped(
    src_i420: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    quality: u8,
) -> io::Result<Vec<u8>> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src_i420.len() < sw * sh * 3 / 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid I420 input for JPEG",
        ));
    }
    let y_plane = &src_i420[..sw * sh];
    let u_plane = &src_i420[sw * sh..sw * sh + (sw / 2) * (sh / 2)];
    let v_plane = &src_i420[sw * sh + (sw / 2) * (sh / 2)..];
    let (crop_x, crop_y, crop_w, crop_h) = compute_center_crop(sw, sh, dw, dh);

    // Pack YCbCr interleaved for jpeg-encoder
    let mut ycbcr = Vec::with_capacity(dw * dh * 3);
    for r in 0..dh {
        let sr = crop_y + (r * crop_h) / dh;
        let uv_r = sr / 2;
        for c in 0..dw {
            let sc = crop_x + (c * crop_w) / dw;
            let uv_c = sc / 2;
            ycbcr.push(y_plane[sr * sw + sc]);
            ycbcr.push(u_plane[uv_r * (sw / 2) + uv_c]);
            ycbcr.push(v_plane[uv_r * (sw / 2) + uv_c]);
        }
    }

    let mut jpeg = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut jpeg, quality);
    encoder
        .encode(&ycbcr, dst_w as u16, dst_h as u16, jpeg_encoder::ColorType::Ycbcr)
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

    #[test]
    fn classify_buffer_kind_handles_fourcc_and_fallbacks() {
        // BLOB takes precedence
        assert_eq!(
            classify_buffer_kind(0x21, 0x22, 0),
            BufferKind::Blob
        );
        assert_eq!(
            classify_buffer_kind(0x22, 0x21, 0),
            BufferKind::Blob
        );
        // IMPLEMENTATION_DEFINED overridden by FourCC
        assert_eq!(
            classify_buffer_kind(0x22, 0x22, DRM_FORMAT_ABGR8888),
            BufferKind::Rgba
        );
        assert_eq!(
            classify_buffer_kind(0x22, 0x22, DRM_FORMAT_XBGR8888),
            BufferKind::Rgba
        );
        assert_eq!(
            classify_buffer_kind(0x22, 0x22, DRM_FORMAT_NV12),
            BufferKind::Yuv420
        );
        assert_eq!(
            classify_buffer_kind(0x22, 0x22, DRM_FORMAT_NV21),
            BufferKind::Yuv420
        );
        assert_eq!(
            classify_buffer_kind(0x22, 0x22, DRM_FORMAT_YUV420),
            BufferKind::Yuv420
        );
        // Legacy fallback when FourCC is unavailable (0)
        assert_eq!(classify_buffer_kind(0x23, 1, 0), BufferKind::Rgba);
        assert_eq!(classify_buffer_kind(0x23, 2, 0), BufferKind::Rgba);
        assert_eq!(classify_buffer_kind(0x23, 0x23, 0), BufferKind::Yuv420);
        assert_eq!(classify_buffer_kind(1, 0, 0), BufferKind::Rgba);
        assert_eq!(classify_buffer_kind(0x23, 0, 0), BufferKind::Yuv420);
    }

    #[test]
    fn center_crop_preserves_aspect_ratio_and_even_alignment() {
        assert_eq!(compute_center_crop(1280, 720, 640, 480), (160, 0, 960, 720));
        assert_eq!(compute_center_crop(640, 480, 1280, 720), (0, 60, 640, 360));
        assert_eq!(compute_center_crop(1280, 720, 1280, 720), (0, 0, 1280, 720));
    }
}

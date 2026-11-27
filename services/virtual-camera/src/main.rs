#![allow(non_snake_case, dead_code, unused_imports)]
rsbinder::include_aidl!("camera");

mod buffer;
mod host_client;
mod metadata;

use android::hardware::camera::common::{
    CameraDeviceStatus::CameraDeviceStatus,
    CameraResourceCost::CameraResourceCost,
    Status::Status as CamStatus,
    VendorTagSection::VendorTagSection,
};
use android::hardware::camera::device::{
    BufferCache::BufferCache,
    BufferStatus::BufferStatus,
    CameraMetadata::CameraMetadata,
    CameraOfflineSessionInfo::CameraOfflineSessionInfo,
    CaptureRequest::CaptureRequest,
    CaptureResult::CaptureResult,
    ErrorCode::ErrorCode,
    ErrorMsg::ErrorMsg,
    HalStream::HalStream,
    ICameraDevice::{BnCameraDevice, ICameraDevice},
    ICameraDeviceCallback::ICameraDeviceCallback,
    ICameraDeviceSession::{BnCameraDeviceSession, ICameraDeviceSession},
    ICameraInjectionSession::ICameraInjectionSession,
    ICameraOfflineSession::ICameraOfflineSession,
    NotifyMsg::NotifyMsg,
    RequestTemplate::RequestTemplate,
    ShutterMsg::ShutterMsg,
    Stream::Stream,
    StreamBuffer::StreamBuffer,
    StreamConfiguration::StreamConfiguration,
    StreamType::StreamType,
};
use android::hardware::camera::provider::{
    CameraIdAndStreamCombination::CameraIdAndStreamCombination,
    ConcurrentCameraIdCombination::ConcurrentCameraIdCombination,
    ICameraProvider::{BnCameraProvider, ICameraProvider},
    ICameraProviderCallback::ICameraProviderCallback,
};
use android::hardware::common::{
    fmq::{
        GrantorDescriptor::GrantorDescriptor,
        MQDescriptor::MQDescriptor,
        SynchronizedReadWrite::SynchronizedReadWrite,
    },
    NativeHandle::NativeHandle,
};
use android::hardware::graphics::common::{
    BufferUsage::BufferUsage,
    Dataspace::Dataspace,
    PixelFormat::PixelFormat,
};
use host_client::{HostClient, STATUS_DISABLED, STATUS_DISCONNECTED, STATUS_IN_USE, STATUS_OK};
use rsbinder::{BinderResult, ExceptionCode, Interface, ParcelFileDescriptor, Status, Strong};
use rsbinder_fmq::{Descriptor as FmqDescriptor, MessageQueue};
use ssal_binder_service::Result;
use std::collections::{HashMap, VecDeque};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

const HAL: &str = "android.hardware.camera.provider.ICameraProvider/internal/0";
const FMQ_CAPACITY: usize = 1024 * 1024;

fn dup_fd(raw: i32) -> std::io::Result<OwnedFd> {
    let dup = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, 0) };
    if dup < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(dup) })
    }
}

fn to_aidl_mq_descriptor<T>(desc: &FmqDescriptor) -> std::io::Result<MQDescriptor<T, SynchronizedReadWrite>> {
    let mut fds = Vec::with_capacity(desc.fds.len());
    for fd in &desc.fds {
        fds.push(ParcelFileDescriptor::new(dup_fd(fd.as_raw_fd())?));
    }
    let grantors = desc
        .grantors
        .iter()
        .map(|g| GrantorDescriptor {
            fdIndex: g.fd_index as i32,
            offset: g.offset as i32,
            extent: g.extent as i64,
        })
        .collect();
    Ok(MQDescriptor {
        grantors,
        handle: NativeHandle {
            fds,
            ints: desc.ints.clone(),
        },
        quantum: desc.quantum as i32,
        flags: 0,
        _phantom_T: std::marker::PhantomData,
        _phantom_Flavor: std::marker::PhantomData,
    })
}

fn map_host_status(status: u8) -> CamStatus {
    match status {
        STATUS_IN_USE => CamStatus::CAMERA_IN_USE,
        STATUS_DISABLED | STATUS_DISCONNECTED => CamStatus::CAMERA_DISCONNECTED,
        _ => CamStatus::INTERNAL_ERROR,
    }
}

fn cam_err(status: CamStatus) -> Status {
    Status::new_service_specific_error(status.0, None)
}

fn parse_camera_id(name: &str) -> Option<u32> {
    let tail = name.rsplit('/').next().unwrap_or(name);
    match tail {
        "0" => Some(0),
        "1" => Some(1),
        _ => None,
    }
}

fn monotonic_ns() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
    }
    ts.tv_sec
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec)
}

#[derive(Clone)]
struct StreamInfo {
    id: i32,
    width: u32,
    height: u32,
    format: PixelFormat,
    buffer_size: usize,
}

struct PendingOutput {
    stream_id: i32,
    buffer_id: i64,
    acquire_fence: Option<OwnedFd>,
}

struct PendingRequest {
    frame_number: i32,
    jpeg_orientation: i32,
    outputs: Vec<PendingOutput>,
}

struct SessionState {
    streams: HashMap<i32, StreamInfo>,
    buffers: HashMap<(i32, i64), buffer::ImportedBuffer>,
    pending: VecDeque<PendingRequest>,
    last_jpeg_orientation: i32,
    in_flight: bool,
    closed: bool,
}

struct CameraDeviceSession {
    camera_id: u32,
    session_id: u64,
    host: Arc<HostClient>,
    callback: Strong<dyn ICameraDeviceCallback>,
    req_fmq: Mutex<MessageQueue<i8>>,
    res_fmq: Mutex<MessageQueue<i8>>,
    req_desc: FmqDescriptor,
    res_desc: FmqDescriptor,
    state: Arc<(Mutex<SessionState>, Condvar)>,
    stop: Arc<AtomicBool>,
    jpeg_configured: AtomicBool,
}

impl Interface for CameraDeviceSession {}

impl CameraDeviceSession {
    fn new(
        camera_id: u32,
        session_id: u64,
        host: Arc<HostClient>,
        callback: Strong<dyn ICameraDeviceCallback>,
    ) -> std::io::Result<Strong<dyn ICameraDeviceSession>> {
        let req_fmq = MessageQueue::<i8>::create(FMQ_CAPACITY, false)
            .map_err(|e| std::io::Error::other(format!("req fmq: {e:?}")))?;
        let res_fmq = MessageQueue::<i8>::create(FMQ_CAPACITY, false)
            .map_err(|e| std::io::Error::other(format!("res fmq: {e:?}")))?;
        let req_desc = req_fmq
            .descriptor()
            .map_err(|e| std::io::Error::other(format!("req desc: {e:?}")))?;
        let res_desc = res_fmq
            .descriptor()
            .map_err(|e| std::io::Error::other(format!("res desc: {e:?}")))?;

        let state = Arc::new((
            Mutex::new(SessionState {
                streams: HashMap::new(),
                buffers: HashMap::new(),
                pending: VecDeque::new(),
                last_jpeg_orientation: 0,
                in_flight: false,
                closed: false,
            }),
            Condvar::new(),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let session = Arc::new(Self {
            camera_id,
            session_id,
            host: Arc::clone(&host),
            callback: callback.clone(),
            req_fmq: Mutex::new(req_fmq),
            res_fmq: Mutex::new(res_fmq),
            req_desc,
            res_desc,
            state: Arc::clone(&state),
            stop: Arc::clone(&stop),
            jpeg_configured: AtomicBool::new(false),
        });

        let worker_session = Arc::clone(&session);
        thread::Builder::new()
            .name(format!("vcam-session-{camera_id}"))
            .spawn(move || worker_session.worker_loop())?;

        Ok(BnCameraDeviceSession::new_binder(SessionWrapper(session)))
    }

    fn abort_request(&self, req: PendingRequest) {
        let err_msg = NotifyMsg::Error(ErrorMsg {
            frameNumber: req.frame_number,
            errorStreamId: -1,
            errorCode: ErrorCode::ERROR_REQUEST,
        });
        if let Err(err) = self.callback.r#notify(&[err_msg]) {
            eprintln!(
                "camera {}: notify(ERROR_REQUEST) failed frame={}: {err:?}",
                self.camera_id, req.frame_number
            );
        }
        let out_buffers = req
            .outputs
            .into_iter()
            .map(|b| StreamBuffer {
                streamId: b.stream_id,
                bufferId: b.buffer_id,
                buffer: NativeHandle {
                    fds: Vec::new(),
                    ints: Vec::new(),
                },
                status: BufferStatus::ERROR,
                acquireFence: NativeHandle {
                    fds: Vec::new(),
                    ints: Vec::new(),
                },
                releaseFence: NativeHandle {
                    fds: b.acquire_fence.map(ParcelFileDescriptor::new).into_iter().collect(),
                    ints: Vec::new(),
                },
            })
            .collect();
        if let Err(err) = self.callback.r#processCaptureResult(&[CaptureResult {
            frameNumber: req.frame_number,
            fmqResultSize: 0,
            result: CameraMetadata {
                metadata: Vec::new(),
            },
            outputBuffers: out_buffers,
            inputBuffer: StreamBuffer {
                streamId: -1,
                bufferId: 0,
                buffer: NativeHandle {
                    fds: Vec::new(),
                    ints: Vec::new(),
                },
                status: BufferStatus::OK,
                acquireFence: NativeHandle {
                    fds: Vec::new(),
                    ints: Vec::new(),
                },
                releaseFence: NativeHandle {
                    fds: Vec::new(),
                    ints: Vec::new(),
                },
            },
            partialResult: 0,
            physicalCameraMetadata: Vec::new(),
        }]) {
            eprintln!(
                "camera {}: abort processCaptureResult failed frame={}: {err:?}",
                self.camera_id, req.frame_number
            );
        }
    }

    fn wait_idle_and_drain(&self, mark_closed: bool) -> Vec<PendingRequest> {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        if mark_closed {
            guard.closed = true;
        }
        let drained: Vec<PendingRequest> = guard.pending.drain(..).collect();
        cv.notify_all();
        let deadline = Instant::now() + Duration::from_secs(1);
        while guard.in_flight {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next_guard, res) = cv.wait_timeout(guard, deadline - now).unwrap();
            guard = next_guard;
            if res.timed_out() {
                break;
            }
        }
        if guard.in_flight {
            eprintln!(
                "camera {}: wait_idle_and_drain timed out with in_flight request",
                self.camera_id
            );
        }
        drained
    }

    fn close_internal(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let drained = self.wait_idle_and_drain(true);
        for req in drained {
            self.abort_request(req);
        }
        {
            let (lock, _) = &*self.state;
            lock.lock().unwrap().buffers.clear();
        }
        let _ = self.host.close(self.camera_id, self.session_id);
    }

    fn worker_loop(self: Arc<Self>) {
        let mut last_seq = 0u64;
        let mut last_ts_ns = 0i64;
        loop {
            let req = {
                let (lock, cv) = &*self.state;
                let mut guard = lock.lock().unwrap();
                while guard.pending.is_empty() && !guard.closed && !self.stop.load(Ordering::Relaxed) {
                    guard = cv.wait(guard).unwrap();
                }
                if guard.closed || self.stop.load(Ordering::Relaxed) {
                    break;
                }
                let next = guard.pending.pop_front();
                if next.is_some() {
                    guard.in_flight = true;
                }
                next
            };

            let Some(req) = req else {
                continue;
            };

            let frame_opt = self.host.wait_frame(
                self.camera_id,
                last_seq,
                Duration::from_millis(250),
            );
            let raw_ts_ns = if let Some(ref frame) = frame_opt {
                last_seq = frame.meta.seq;
                frame.meta.timestamp_ns
            } else {
                monotonic_ns()
            };
            let ts_ns = raw_ts_ns.max(last_ts_ns.saturating_add(1));
            last_ts_ns = ts_ns;

            let wants_blob = self.jpeg_configured.load(Ordering::Relaxed) && {
                let (lock, _) = &*self.state;
                let guard = lock.lock().unwrap();
                req.outputs.iter().any(|out| {
                    guard
                        .streams
                        .get(&out.stream_id)
                        .is_some_and(|s| s.format == PixelFormat::BLOB)
                })
            };
            let host_jpeg = if wants_blob {
                let jpeg = self.host.capture_jpeg(
                    self.camera_id,
                    self.session_id,
                    req.jpeg_orientation,
                    Duration::from_millis(2500),
                );
                eprintln!(
                    "camera {}: capture_jpeg frame={} orient={} ok={}",
                    self.camera_id,
                    req.frame_number,
                    req.jpeg_orientation,
                    jpeg.is_some()
                );
                jpeg
            } else {
                None
            };

            let shutter = NotifyMsg::Shutter(ShutterMsg {
                frameNumber: req.frame_number,
                timestamp: ts_ns,
                readoutTimestamp: ts_ns,
            });
            let notify_res = self.callback.r#notify(&[shutter]);
            if let Err(err) = &notify_res {
                eprintln!(
                    "camera {}: notify(shutter) failed frame={}: {err:?}",
                    self.camera_id, req.frame_number
                );
            }

            let mut out_buffers = Vec::with_capacity(req.outputs.len());
            {
                let (lock, _) = &*self.state;
                let guard = lock.lock().unwrap();
                for out in req.outputs {
                    let mut ok = false;
                    let mut release_fence: Option<OwnedFd> = None;
                    if let Some(stream) = guard.streams.get(&out.stream_id) {
                        if let Some(imported) = guard.buffers.get(&(out.stream_id, out.buffer_id)) {
                            let write_res = if stream.format == PixelFormat::BLOB {
                                if let Some(ref jpeg) = host_jpeg {
                                    imported.write_jpeg_bytes(
                                        jpeg.as_bytes(),
                                        stream.buffer_size,
                                        out.acquire_fence,
                                    )
                                } else if let Some(ref frame) = frame_opt {
                                    imported.write_i420(
                                        frame.as_bytes(),
                                        frame.meta.width,
                                        frame.meta.height,
                                        stream.width,
                                        stream.height,
                                        stream.buffer_size,
                                        out.acquire_fence,
                                    )
                                } else {
                                    Err(std::io::Error::new(
                                        std::io::ErrorKind::TimedOut,
                                        "no JPEG or YUV frame available",
                                    ))
                                }
                            } else if let Some(ref frame) = frame_opt {
                                imported.write_i420(
                                    frame.as_bytes(),
                                    frame.meta.width,
                                    frame.meta.height,
                                    stream.width,
                                    stream.height,
                                    stream.buffer_size,
                                    out.acquire_fence,
                                )
                            } else {
                                Err(std::io::Error::new(
                                    std::io::ErrorKind::TimedOut,
                                    "no YUV frame available",
                                ))
                            };
                            match write_res {
                                Ok(fence_opt) => {
                                    ok = true;
                                    release_fence = fence_opt;
                                }
                                Err(err) => {
                                    if req.frame_number < 10 || req.frame_number % 60 == 0 {
                                        eprintln!(
                                            "camera {}: write buffer failed frame={} stream={} buf={}: {err}",
                                            self.camera_id, req.frame_number, out.stream_id, out.buffer_id
                                        );
                                    }
                                }
                            }
                        } else if req.frame_number < 10 || req.frame_number % 60 == 0 {
                            eprintln!(
                                "camera {}: missing cached buffer frame={} stream={} buf={}",
                                self.camera_id, req.frame_number, out.stream_id, out.buffer_id
                            );
                        }
                    } else if req.frame_number < 10 || req.frame_number % 60 == 0 {
                        eprintln!(
                            "camera {}: missing stream frame={} stream={}",
                            self.camera_id, req.frame_number, out.stream_id
                        );
                    }
                    out_buffers.push(StreamBuffer {
                        streamId: out.stream_id,
                        bufferId: out.buffer_id,
                        buffer: NativeHandle {
                            fds: Vec::new(),
                            ints: Vec::new(),
                        },
                        status: if ok {
                            BufferStatus::OK
                        } else {
                            BufferStatus::ERROR
                        },
                        acquireFence: NativeHandle {
                            fds: Vec::new(),
                            ints: Vec::new(),
                        },
                        releaseFence: NativeHandle {
                            fds: release_fence.map(ParcelFileDescriptor::new).into_iter().collect(),
                            ints: Vec::new(),
                        },
                    });
                }
            }

            let res_meta = metadata::build_capture_result(ts_ns);
            let result = CaptureResult {
                frameNumber: req.frame_number,
                fmqResultSize: 0,
                result: CameraMetadata { metadata: res_meta },
                outputBuffers: out_buffers,
                inputBuffer: StreamBuffer {
                    streamId: -1,
                    bufferId: 0,
                    buffer: NativeHandle {
                        fds: Vec::new(),
                        ints: Vec::new(),
                    },
                    status: BufferStatus::OK,
                    acquireFence: NativeHandle {
                        fds: Vec::new(),
                        ints: Vec::new(),
                    },
                    releaseFence: NativeHandle {
                        fds: Vec::new(),
                        ints: Vec::new(),
                    },
                },
                partialResult: 1,
                physicalCameraMetadata: Vec::new(),
            };
            let out_summary: Vec<(i32, i64, i32)> = result
                .outputBuffers
                .iter()
                .map(|b| (b.streamId, b.bufferId, b.status.0))
                .collect();
            let cb_res = self.callback.r#processCaptureResult(&[result]);
            if let Err(err) = &cb_res {
                eprintln!(
                    "camera {}: processCaptureResult failed frame={} bufs={out_summary:?}: {err:?}",
                    self.camera_id, req.frame_number
                );
            } else if req.frame_number < 10 || req.frame_number % 60 == 0 {
                eprintln!(
                    "camera {}: processCaptureResult ok frame={} bufs={out_summary:?}",
                    self.camera_id, req.frame_number
                );
            }

            {
                let (lock, cv) = &*self.state;
                let mut guard = lock.lock().unwrap();
                guard.in_flight = false;
                cv.notify_all();
            }
        }
    }
}

struct SessionWrapper(Arc<CameraDeviceSession>);

impl Drop for SessionWrapper {
    fn drop(&mut self) {
        self.0.close_internal();
    }
}

impl Interface for SessionWrapper {}

impl ICameraDeviceSession for SessionWrapper {
    fn r#close(&self) -> BinderResult<()> {
        self.0.close_internal();
        Ok(())
    }

    fn r#configureStreams(
        &self,
        requested_configuration: &StreamConfiguration,
    ) -> BinderResult<Vec<HalStream>> {
        let mut hal_streams = Vec::with_capacity(requested_configuration.streams.len());
        let mut target_w = 1280u32;
        let mut target_h = 720u32;
        let mut best_area = 0u64;
        let mut jpeg_w = 0u32;
        let mut jpeg_h = 0u32;
        let mut best_jpeg_area = 0u64;

        {
            let (lock, _) = &*self.0.state;
            let mut guard = lock.lock().unwrap();
            guard.streams.clear();
            guard.buffers.clear();

            for s in &requested_configuration.streams {
                if s.streamType != StreamType::OUTPUT {
                    return Err(cam_err(CamStatus::ILLEGAL_ARGUMENT));
                }
                let override_fmt = if s.format == PixelFormat::IMPLEMENTATION_DEFINED {
                    PixelFormat::YCBCR_420_888
                } else {
                    s.format
                };
                if override_fmt != PixelFormat::BLOB {
                    let w = s.width.max(16) as u32;
                    let h = s.height.max(16) as u32;
                    let area = (w as u64) * (h as u64);
                    if area > best_area {
                        target_w = w;
                        target_h = h;
                        best_area = area;
                    }
                } else {
                    let w = s.width.max(16) as u32;
                    let h = s.height.max(16) as u32;
                    let area = (w as u64) * (h as u64);
                    if area > best_jpeg_area {
                        jpeg_w = w;
                        jpeg_h = h;
                        best_jpeg_area = area;
                    }
                }
                eprintln!(
                    "camera {}: configureStream id={} {}x{} req_fmt={} override_fmt={}",
                    self.0.camera_id,
                    s.id,
                    s.width,
                    s.height,
                    s.format.0,
                    override_fmt.0
                );
                guard.streams.insert(
                    s.id,
                    StreamInfo {
                        id: s.id,
                        width: s.width.max(1) as u32,
                        height: s.height.max(1) as u32,
                        format: override_fmt,
                        buffer_size: s.bufferSize.max(0) as usize,
                    },
                );
                hal_streams.push(HalStream {
                    id: s.id,
                    overrideFormat: override_fmt,
                    producerUsage: BufferUsage(BufferUsage::CPU_WRITE_OFTEN.0),
                    consumerUsage: BufferUsage(0),
                    maxBuffers: 4,
                    overrideDataSpace: s.dataSpace,
                    physicalCameraId: s.physicalCameraId.clone(),
                    supportOffline: false,
                });
            }
        }

        self.0
            .jpeg_configured
            .store(jpeg_w > 0 && jpeg_h > 0, Ordering::Relaxed);
        match self.0.host.configure(
            self.0.camera_id,
            self.0.session_id,
            target_w,
            target_h,
            30,
            jpeg_w,
            jpeg_h,
        ) {
            Ok(status) if status != STATUS_OK => {
                return Err(cam_err(map_host_status(status)));
            }
            Err(err) => {
                eprintln!("camera {}: relay MSG_CONFIGURE failed: {err}", self.0.camera_id);
                return Err(cam_err(CamStatus::CAMERA_DISCONNECTED));
            }
            Ok(_) => {}
        }
        Ok(hal_streams)
    }

    fn r#constructDefaultRequestSettings(
        &self,
        r#type: RequestTemplate,
    ) -> BinderResult<CameraMetadata> {
        Ok(CameraMetadata {
            metadata: metadata::build_default_request_settings(r#type.0),
        })
    }

    fn r#flush(&self) -> BinderResult<()> {
        let drained = self.0.wait_idle_and_drain(false);
        let drained_len = drained.len();
        for req in drained {
            self.0.abort_request(req);
        }
        if drained_len > 0 {
            eprintln!(
                "camera {}: flush completed drained={drained_len}",
                self.0.camera_id
            );
        }
        Ok(())
    }

    fn r#getCaptureRequestMetadataQueue(&self) -> BinderResult<MQDescriptor<i8, SynchronizedReadWrite>> {
        to_aidl_mq_descriptor(&self.0.req_desc)
            .map_err(|_| Status::from(ExceptionCode::ServiceSpecific))
    }

    fn r#getCaptureResultMetadataQueue(&self) -> BinderResult<MQDescriptor<i8, SynchronizedReadWrite>> {
        to_aidl_mq_descriptor(&self.0.res_desc)
            .map_err(|_| Status::from(ExceptionCode::ServiceSpecific))
    }

    fn r#isReconfigurationRequired(
        &self,
        _old_session_params: &CameraMetadata,
        _new_session_params: &CameraMetadata,
    ) -> BinderResult<bool> {
        Ok(false)
    }

    fn r#processCaptureRequest(
        &self,
        requests: &[CaptureRequest],
        caches_to_remove: &[BufferCache],
    ) -> BinderResult<i32> {
        let (lock, cv) = &*self.0.state;
        let (stream_snapshot, mut current_jpeg_orientation): (HashMap<i32, (u32, u32, i32)>, i32) = {
            let mut guard = lock.lock().unwrap();
            for c in caches_to_remove {
                guard.buffers.remove(&(c.streamId, c.bufferId));
            }
            let map = guard
                .streams
                .iter()
                .map(|(&id, s)| (id, (s.width, s.height, s.format.0)))
                .collect();
            (map, guard.last_jpeg_orientation)
        };

        let mut imported_batch: Vec<((i32, i64), buffer::ImportedBuffer)> = Vec::new();
        let mut pending_batch: Vec<PendingRequest> = Vec::with_capacity(requests.len());
        let mut count = 0i32;

        for req in requests {
            if req.frameNumber < 10 || req.frameNumber % 60 == 0 {
                eprintln!(
                    "camera {}: processCaptureRequest frame={} outputs={} fmq_settings={} settings={} input_stream={} phys={} caches_to_remove={}",
                    self.0.camera_id,
                    req.frameNumber,
                    req.outputBuffers.len(),
                    req.fmqSettingsSize,
                    req.settings.metadata.len(),
                    req.inputBuffer.streamId,
                    req.physicalCameraSettings.len(),
                    caches_to_remove.len()
                );
            }
            if req.fmqSettingsSize > 0 {
                let mut fmq = self.0.req_fmq.lock().unwrap();
                let mut settings_buf = vec![0i8; req.fmqSettingsSize as usize];
                if fmq.read(&mut settings_buf).is_ok() {
                    let bytes = unsafe {
                        std::slice::from_raw_parts(
                            settings_buf.as_ptr().cast::<u8>(),
                            settings_buf.len(),
                        )
                    };
                    if let Some(orient) = metadata::find_i32_tag(bytes, metadata::TAG_JPEG_ORIENTATION) {
                        current_jpeg_orientation = orient;
                    }
                }
            } else if !req.settings.metadata.is_empty() {
                if let Some(orient) =
                    metadata::find_i32_tag(&req.settings.metadata, metadata::TAG_JPEG_ORIENTATION)
                {
                    current_jpeg_orientation = orient;
                }
            }
            let mut outputs = Vec::with_capacity(req.outputBuffers.len());
            for buf in &req.outputBuffers {
                if req.frameNumber < 10 || req.frameNumber % 60 == 0 {
                    eprintln!(
                        "camera {}: enqueue frame={} stream={} buf={} fds={} ints={}",
                        self.0.camera_id,
                        req.frameNumber,
                        buf.streamId,
                        buf.bufferId,
                        buf.buffer.fds.len(),
                        buf.buffer.ints.len()
                    );
                }
                if !buf.buffer.fds.is_empty() {
                    let raw_fds: Vec<i32> =
                        buf.buffer.fds.iter().map(|pfd| pfd.as_raw_fd()).collect();
                    let (stream_w, stream_h, stream_fmt) = stream_snapshot
                        .get(&buf.streamId)
                        .copied()
                        .unwrap_or((1, 1, 0));
                    match buffer::ImportedBuffer::import(
                        &raw_fds,
                        &buf.buffer.ints,
                        stream_w,
                        stream_h,
                        stream_fmt,
                    ) {
                        Ok(imported) => {
                            imported_batch.push(((buf.streamId, buf.bufferId), imported));
                        }
                        Err(err) => {
                            eprintln!(
                                "camera {}: import buffer failed stream={} buf={}: {err}",
                                self.0.camera_id, buf.streamId, buf.bufferId
                            );
                        }
                    }
                }
                let acquire_fence = buf
                    .acquireFence
                    .fds
                    .first()
                    .and_then(|pfd| dup_fd(pfd.as_raw_fd()).ok());
                outputs.push(PendingOutput {
                    stream_id: buf.streamId,
                    buffer_id: buf.bufferId,
                    acquire_fence,
                });
            }
            pending_batch.push(PendingRequest {
                frame_number: req.frameNumber,
                jpeg_orientation: current_jpeg_orientation,
                outputs,
            });
            count += 1;
        }

        {
            let mut guard = lock.lock().unwrap();
            guard.last_jpeg_orientation = current_jpeg_orientation;
            for (key, imported) in imported_batch {
                guard.buffers.insert(key, imported);
            }
            for req in pending_batch {
                guard.pending.push_back(req);
            }
            cv.notify_all();
        }
        Ok(count)
    }

    fn r#signalStreamFlush(&self, _stream_ids: &[i32], _stream_config_counter: i32) -> BinderResult<()> {
        Ok(())
    }

    fn r#switchToOffline(
        &self,
        _streams_to_keep: &[i32],
        _offline_session_info: &mut CameraOfflineSessionInfo,
    ) -> BinderResult<Strong<dyn ICameraOfflineSession>> {
        Err(cam_err(CamStatus::OPERATION_NOT_SUPPORTED))
    }

    fn r#repeatingRequestEnd(&self, _frame_number: i32, _stream_ids: &[i32]) -> BinderResult<()> {
        Ok(())
    }
}

struct CameraDevice {
    camera_id: u32,
    host: Arc<HostClient>,
    used_fallback: Arc<AtomicBool>,
}

impl Interface for CameraDevice {}

impl ICameraDevice for CameraDevice {
    fn r#getCameraCharacteristics(&self) -> BinderResult<CameraMetadata> {
        let facing_front = self.camera_id == 1;
        let default_orient = if facing_front { 270 } else { 90 };
        let meta = if let Some(hello) = self.host.hello_info() {
            if let Some(Some(profile)) = hello.profiles.get(self.camera_id as usize) {
                eprintln!(
                    "camera {}: characteristics from host profile active={}x{} yuv={} jpeg={} max_jpeg={}",
                    self.camera_id,
                    profile.active_w,
                    profile.active_h,
                    profile.yuv_sizes.len(),
                    profile.jpeg_sizes.len(),
                    hello.jpeg_max_size
                );
                metadata::build_static_characteristics_for_profile(&metadata::StaticCameraProfile {
                    facing_front,
                    orientation: profile.orientation,
                    active_w: profile.active_w,
                    active_h: profile.active_h,
                    phys_w_mm: profile.phys_w_mm,
                    phys_h_mm: profile.phys_h_mm,
                    yuv_sizes: &profile.yuv_sizes,
                    jpeg_sizes: &profile.jpeg_sizes,
                    jpeg_max_size: hello.jpeg_max_size as i32,
                })
            } else {
                self.used_fallback.store(true, Ordering::Relaxed);
                eprintln!(
                    "camera {}: characteristics fallback (missing host profile)",
                    self.camera_id
                );
                metadata::build_static_characteristics(facing_front, default_orient)
            }
        } else {
            self.used_fallback.store(true, Ordering::Relaxed);
            eprintln!(
                "camera {}: characteristics fallback (host not connected yet)",
                self.camera_id
            );
            metadata::build_static_characteristics(facing_front, default_orient)
        };
        Ok(CameraMetadata { metadata: meta })
    }

    fn r#getPhysicalCameraCharacteristics(
        &self,
        _physical_camera_id: &str,
    ) -> BinderResult<CameraMetadata> {
        Err(cam_err(CamStatus::ILLEGAL_ARGUMENT))
    }

    fn r#getResourceCost(&self) -> BinderResult<CameraResourceCost> {
        Ok(CameraResourceCost {
            resourceCost: 50,
            conflictingDevices: Vec::new(),
        })
    }

    fn r#isStreamCombinationSupported(
        &self,
        _streams: &StreamConfiguration,
    ) -> BinderResult<bool> {
        Ok(true)
    }

    fn r#open(
        &self,
        callback: &Strong<dyn ICameraDeviceCallback>,
    ) -> BinderResult<Strong<dyn ICameraDeviceSession>> {
        let id = self.camera_id;
        eprintln!("camera {id}: open requested");
        let session_id = match self.host.open(id) {
            Ok((status, sid)) => {
                eprintln!("camera {id}: relay MSG_OPEN status={status} sid={sid}");
                if status != STATUS_OK {
                    return Err(cam_err(map_host_status(status)));
                }
                sid
            }
            Err(error) => {
                eprintln!("camera {id}: relay MSG_OPEN failed: {error}");
                return Err(cam_err(CamStatus::CAMERA_DISCONNECTED));
            }
        };
        CameraDeviceSession::new(id, session_id, Arc::clone(&self.host), callback.clone()).map_err(|error| {
            let _ = self.host.close(id, session_id);
            eprintln!("camera {id}: session creation failed: {error}");
            cam_err(CamStatus::INTERNAL_ERROR)
        })
    }

    fn r#openInjectionSession(
        &self,
        _callback: &Strong<dyn ICameraDeviceCallback>,
    ) -> BinderResult<Strong<dyn ICameraInjectionSession>> {
        Err(cam_err(CamStatus::OPERATION_NOT_SUPPORTED))
    }

    fn r#setTorchMode(&self, on: bool) -> BinderResult<()> {
        let _ = self.host.set_control(self.camera_id, on, 100);
        Ok(())
    }

    fn r#turnOnTorchWithStrengthLevel(&self, _torch_strength: i32) -> BinderResult<()> {
        Err(cam_err(CamStatus::OPERATION_NOT_SUPPORTED))
    }

    fn r#getTorchStrengthLevel(&self) -> BinderResult<i32> {
        Err(cam_err(CamStatus::OPERATION_NOT_SUPPORTED))
    }
}

struct CameraProvider {
    host: Arc<HostClient>,
    callback: Arc<Mutex<Option<Strong<dyn ICameraProviderCallback>>>>,
    used_fallback: Arc<AtomicBool>,
    watcher_started: AtomicBool,
}

impl Interface for CameraProvider {}

impl ICameraProvider for CameraProvider {
    fn r#setCallback(&self, callback: &Strong<dyn ICameraProviderCallback>) -> BinderResult<()> {
        *self.callback.lock().unwrap() = Some(callback.clone());
        let _ = callback.r#cameraDeviceStatusChange(
            "device@1.1/internal/0",
            CameraDeviceStatus::PRESENT,
        );
        let _ = callback.r#cameraDeviceStatusChange(
            "device@1.1/internal/1",
            CameraDeviceStatus::PRESENT,
        );
        if !self.watcher_started.swap(true, Ordering::Relaxed) {
            let host = Arc::clone(&self.host);
            let cb_slot = Arc::clone(&self.callback);
            let used_fallback = Arc::clone(&self.used_fallback);
            let _ = thread::Builder::new()
                .name("vcam-hello-watch".into())
                .spawn(move || {
                    loop {
                        thread::sleep(Duration::from_secs(1));
                        if let Some(hello) = host.hello_info() {
                            if hello.profiles[0].is_some() || hello.profiles[1].is_some() {
                                if used_fallback.swap(false, Ordering::Relaxed) {
                                    eprintln!("virtual-camera: host profile ready, refreshing camera characteristics");
                                    if let Some(cb) = cb_slot.lock().unwrap().as_ref() {
                                        for dev in ["device@1.1/internal/0", "device@1.1/internal/1"] {
                                            let _ = cb.r#cameraDeviceStatusChange(dev, CameraDeviceStatus::NOT_PRESENT);
                                            let _ = cb.r#cameraDeviceStatusChange(dev, CameraDeviceStatus::PRESENT);
                                        }
                                    }
                                }
                                break;
                            }
                        }
                    }
                });
        }
        Ok(())
    }

    fn r#getVendorTags(&self) -> BinderResult<Vec<VendorTagSection>> {
        Ok(Vec::new())
    }

    fn r#getCameraIdList(&self) -> BinderResult<Vec<String>> {
        Ok(vec![
            "device@1.1/internal/0".to_string(),
            "device@1.1/internal/1".to_string(),
        ])
    }

    fn r#getCameraDeviceInterface(
        &self,
        camera_device_name: &str,
    ) -> BinderResult<Strong<dyn ICameraDevice>> {
        let Some(camera_id) = parse_camera_id(camera_device_name) else {
            return Err(cam_err(CamStatus::ILLEGAL_ARGUMENT));
        };
        Ok(BnCameraDevice::new_binder(CameraDevice {
            camera_id,
            host: Arc::clone(&self.host),
            used_fallback: Arc::clone(&self.used_fallback),
        }))
    }

    fn r#notifyDeviceStateChange(&self, _new_state: i64) -> BinderResult<()> {
        Ok(())
    }

    fn r#getConcurrentCameraIds(&self) -> BinderResult<Vec<ConcurrentCameraIdCombination>> {
        Ok(Vec::new())
    }

    fn r#isConcurrentStreamCombinationSupported(
        &self,
        _combinations: &[CameraIdAndStreamCombination],
    ) -> BinderResult<bool> {
        Ok(false)
    }
}

fn serve(device: u64, hwbinder: Option<u64>, context: &str) -> Result<()> {
    ssal_binder_service::init_with_hwbinder(device, hwbinder, context)?;
    let provider = BnCameraProvider::new_binder(CameraProvider {
        host: HostClient::new(),
        callback: Arc::new(Mutex::new(None)),
        used_fallback: Arc::new(AtomicBool::new(false)),
        watcher_started: AtomicBool::new(false),
    });
    ssal_binder_service::register(HAL, provider)?;
    let _ = rsbinder::ProcessState::join_thread_pool();
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("serve") if args.len() == 4 => args[2]
            .parse()
            .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)
            .and_then(|device| serve(device, None, &args[3])),
        Some("serve") if args.len() == 5 => {
            let device = args[2].parse().map_err(|e| Box::new(e) as Box<dyn std::error::Error>);
            let hwbinder = args[4].parse().map_err(|e| Box::new(e) as Box<dyn std::error::Error>);
            match (device, hwbinder) {
                (Ok(d), Ok(hw)) => serve(d, Some(hw), &args[3]),
                (Err(e), _) | (_, Err(e)) => Err(e),
            }
        }
        _ => Err("usage: ssal-virtual-camera serve <device> <context> [hwbinder-rdev]".into()),
    };
    if let Err(error) = result {
        eprintln!("ssal-virtual-camera: {error}");
        std::process::exit(1);
    }
}

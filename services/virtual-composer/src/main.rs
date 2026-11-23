#![allow(non_snake_case, dead_code, unused_imports)]
rsbinder::include_aidl!("composer3");

mod presenter;
mod release;

use android::hardware::common::NativeHandle::NativeHandle;
use android::hardware::graphics::common::{
    Dataspace::Dataspace, DisplayDecorationSupport::DisplayDecorationSupport, Hdr::Hdr,
    HdrConversionCapability::HdrConversionCapability, HdrConversionStrategy::HdrConversionStrategy,
    PixelFormat::PixelFormat, Transform::Transform,
};
use android::hardware::graphics::composer3::{
    Capability::Capability,
    ChangedCompositionLayer::ChangedCompositionLayer,
    ChangedCompositionTypes::ChangedCompositionTypes,
    ColorMode::ColorMode,
    CommandError::CommandError,
    CommandResultPayload::CommandResultPayload,
    Composition::Composition,
    ContentType::ContentType,
    DisplayAttribute::DisplayAttribute,
    DisplayCapability::DisplayCapability,
    DisplayCommand::DisplayCommand,
    DisplayConnectionType::DisplayConnectionType,
    DisplayContentSample::DisplayContentSample,
    DisplayContentSamplingAttributes::DisplayContentSamplingAttributes,
    DisplayIdentification::DisplayIdentification,
    FormatColorComponent::FormatColorComponent,
    HdrCapabilities::HdrCapabilities,
    IComposer::{BnComposer, IComposer},
    IComposerCallback::IComposerCallback,
    IComposerClient::{
        BnComposerClient, IComposerClient, EX_BAD_CONFIG, EX_BAD_DISPLAY, EX_BAD_LAYER,
        EX_NO_RESOURCES, EX_UNSUPPORTED,
    },
    OverlayProperties::OverlayProperties,
    PerFrameMetadataKey::PerFrameMetadataKey,
    PowerMode::PowerMode,
    PresentFence::PresentFence,
    PresentOrValidate::{PresentOrValidate, Result::Result as PresentOrValidateResult},
    ReadbackBufferAttributes::ReadbackBufferAttributes,
    ReleaseFences::ReleaseFences,
    RenderIntent::RenderIntent,
    VirtualDisplay::VirtualDisplay,
    VsyncPeriodChangeConstraints::VsyncPeriodChangeConstraints,
    VsyncPeriodChangeTimeline::VsyncPeriodChangeTimeline,
};
use rsbinder::{BinderResult, Interface, ParcelFileDescriptor, Status, StatusCode, Strong};
use ssal_binder_service::Result;
use std::collections::BTreeMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender},
    Arc, Mutex,
};
use std::time::Duration;

const HAL_SERVICE: &str = "android.hardware.graphics.composer3.IComposer/default";
const DISPLAY_ID: i64 = 0;
const DPI_MILLIS: i32 = 320_000; // 320 dpi * 1000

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

fn advance_vsync_deadline(deadline_ns: i64, now_ns: i64, period_ns: i64) -> (i64, i64) {
    let following_ns = deadline_ns.saturating_add(period_ns);
    if following_ns > now_ns {
        (deadline_ns, following_ns)
    } else {
        (now_ns, now_ns.saturating_add(period_ns))
    }
}

fn host_vsync_deadline(anchor_ns: i64, now_ns: i64, last_ns: i64, period_ns: i64) -> i64 {
    // Re-anchoring must not emit a second tick next to the previous one.
    let earliest_ns = (now_ns + 1).max(last_ns + period_ns / 2);
    earliest_ns + (anchor_ns - earliest_ns).rem_euclid(period_ns)
}

fn service_error(code: i32) -> Status {
    Status::new_service_specific_error(code, None)
}

struct VsyncState {
    enabled: bool,
    stopped: bool,
}

struct DisplayState {
    next_layer_id: i64,
    layers: BTreeMap<i64, Composition>,
    power_mode: PowerMode,
    color_mode: ColorMode,
    client_target_slot_count: i32,
    queried_mode: presenter::DisplayMode,
    client_target_mode: presenter::DisplayMode,
    present_count: u64,
    current_slot: Option<i32>,
    current_dataspace: i32,
    current_acquire_fence: Option<OwnedFd>,
    current_acquire_valid: bool,
}

impl Default for DisplayState {
    fn default() -> Self {
        Self {
            next_layer_id: 1,
            layers: BTreeMap::new(),
            power_mode: PowerMode::ON,
            color_mode: ColorMode::NATIVE,
            client_target_slot_count: 3,
            queried_mode: presenter::DisplayMode::default(),
            client_target_mode: presenter::DisplayMode::default(),
            present_count: 0,
            current_slot: None,
            current_dataspace: 0,
            current_acquire_fence: None,
            current_acquire_valid: true,
        }
    }
}

struct VirtualComposerClient {
    state: Mutex<DisplayState>,
    vsync: Arc<Mutex<VsyncState>>,
    wake_vsync: SyncSender<()>,
    vsync_events: Mutex<Option<Receiver<()>>>,
    presenter: Arc<presenter::PresenterBridge>,
}

impl VirtualComposerClient {
    fn new(presenter: Arc<presenter::PresenterBridge>) -> Self {
        let (wake_vsync, events) = sync_channel(1);
        Self {
            state: Mutex::new(DisplayState::default()),
            vsync: Arc::new(Mutex::new(VsyncState {
                enabled: false,
                stopped: false,
            })),
            wake_vsync,
            vsync_events: Mutex::new(Some(events)),
            presenter,
        }
    }

    fn check_display(&self, display: i64) -> BinderResult<()> {
        if display != DISPLAY_ID {
            return Err(service_error(EX_BAD_DISPLAY));
        }
        Ok(())
    }

    fn start_vsync_thread(
        &self,
        events: Receiver<()>,
        callback: Strong<dyn IComposerCallback>,
        mut announced_config: i32,
    ) {
        let vsync = Arc::clone(&self.vsync);
        let presenter = Arc::clone(&self.presenter);
        std::thread::spawn(move || {
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS, 0, -16);
            }
            let mut next_vsync_ns = None;
            let mut last_vsync_ns = 0;
            let mut retry_vsync_at_ns = 0;
            loop {
                let (enabled, stopped) = {
                    let state = vsync.lock().unwrap();
                    (state.enabled, state.stopped)
                };
                if stopped {
                    return;
                }
                let (config, mode, anchor_ns) = presenter.vsync_timing();
                if config != announced_config {
                    announced_config = config;
                    next_vsync_ns = None;
                    if let Err(err) = callback.r#onHotplug(DISPLAY_ID, true) {
                        eprintln!(
                            "virtual_composer_mode_hotplug_err config={config} error={err:?}"
                        );
                        if err.transaction_error() == StatusCode::DeadObject {
                            return;
                        }
                    }
                }
                if !enabled {
                    next_vsync_ns = None;
                    if events.recv().is_err() {
                        return;
                    }
                    continue;
                }
                let period_ns = i64::from(mode.period_ns.max(1));
                let now_ns = monotonic_ns();
                let host_anchor = anchor_ns
                    .filter(|anchor| now_ns - anchor <= presenter::VSYNC_ANCHOR_TTL_NS);
                let host_synced = host_anchor.is_some();
                let deadline_ns = match host_anchor {
                    Some(anchor) => host_vsync_deadline(anchor, now_ns, last_vsync_ns, period_ns),
                    None => next_vsync_ns.unwrap_or(now_ns + period_ns),
                };
                let wait_ns = deadline_ns
                    .max(retry_vsync_at_ns)
                    .saturating_sub(now_ns)
                    .max(0) as u64;
                match events.recv_timeout(Duration::from_nanos(wait_ns)) {
                    Ok(()) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                let now_ns = monotonic_ns();
                let (ts, next_ns) = if host_synced {
                    let ts = deadline_ns + (now_ns - deadline_ns).max(0) / period_ns * period_ns;
                    (ts, ts + period_ns)
                } else {
                    advance_vsync_deadline(deadline_ns, now_ns, period_ns)
                };
                next_vsync_ns = Some(next_ns);
                if vsync.lock().unwrap().enabled && presenter.display_config().0 == config {
                    match callback.r#onVsync(DISPLAY_ID, ts, mode.period_ns) {
                        Ok(()) => {
                            last_vsync_ns = ts;
                            retry_vsync_at_ns = 0;
                        }
                        Err(err) => {
                            let dead = err.transaction_error() == StatusCode::DeadObject;
                            if retry_vsync_at_ns == 0 || dead {
                                eprintln!(
                                    "virtual_composer_on_vsync_err display={} period_ns={} error={:?}",
                                    DISPLAY_ID, mode.period_ns, err
                                );
                            }
                            if dead {
                                return;
                            }
                            // A backed-up Binder receiver cannot use missed VSYNC ticks.
                            retry_vsync_at_ns = monotonic_ns() + 1_000_000_000;
                        }
                    }
                }
            }
        });
    }
}

impl Drop for VirtualComposerClient {
    fn drop(&mut self) {
        let mut guard = self.vsync.lock().unwrap();
        guard.stopped = true;
        guard.enabled = false;
        let _ = self.wake_vsync.try_send(());
    }
}

impl Interface for VirtualComposerClient {}

impl IComposerClient for VirtualComposerClient {
    fn r#createLayer(&self, display: i64, _buffer_slot_count: i32) -> BinderResult<i64> {
        self.check_display(display)?;
        let mut state = self.state.lock().unwrap();
        let id = state.next_layer_id;
        state.next_layer_id += 1;
        state.layers.insert(id, Composition::INVALID);
        Ok(id)
    }

    fn r#createVirtualDisplay(
        &self,
        _width: i32,
        _height: i32,
        _format_hint: PixelFormat,
        _output_buffer_slot_count: i32,
    ) -> BinderResult<VirtualDisplay> {
        Err(service_error(EX_NO_RESOURCES))
    }

    fn r#destroyLayer(&self, display: i64, layer: i64) -> BinderResult<()> {
        self.check_display(display)?;
        let mut state = self.state.lock().unwrap();
        if state.layers.remove(&layer).is_none() {
            return Err(service_error(EX_BAD_LAYER));
        }
        Ok(())
    }

    fn r#destroyVirtualDisplay(&self, _display: i64) -> BinderResult<()> {
        Err(service_error(EX_BAD_DISPLAY))
    }

    fn r#executeCommands(
        &self,
        commands: &[DisplayCommand],
    ) -> BinderResult<Vec<CommandResultPayload>> {
        let mut results = Vec::new();
        let mut state = self.state.lock().unwrap();

        for (index, cmd) in commands.iter().enumerate() {
            if cmd.r#display != DISPLAY_ID {
                results.push(CommandResultPayload::r#Error(CommandError {
                    r#commandIndex: index as i32,
                    r#errorCode: EX_BAD_DISPLAY,
                }));
                continue;
            }

            for layer_cmd in &cmd.r#layers {
                if let Some(comp) = &layer_cmd.r#composition {
                    if let Some(entry) = state.layers.get_mut(&layer_cmd.r#layer) {
                        *entry = comp.r#composition;
                    }
                }
            }

            if let Some(client_target) = &cmd.r#clientTarget {
                let slot = client_target.r#buffer.r#slot;
                state.current_slot = Some(slot);
                state.current_dataspace = client_target.r#dataspace.0;
                if let Some(handle) = &client_target.r#buffer.r#handle {
                    let fds: Vec<OwnedFd> = handle
                        .r#fds
                        .iter()
                        .filter_map(|pfd| presenter::dup_fd(pfd.as_raw_fd()))
                        .collect();
                    self.presenter.cache_handle(
                        slot,
                        fds,
                        handle.r#ints.clone(),
                        state.client_target_mode,
                    );
                }
                state.current_acquire_fence = client_target
                    .r#buffer
                    .r#fence
                    .as_ref()
                    .and_then(|pfd| presenter::dup_fd(pfd.as_raw_fd()));
                state.current_acquire_valid = client_target.r#buffer.r#fence.is_none()
                    || state.current_acquire_fence.is_some();
            }

            if cmd.r#validateDisplay || cmd.r#presentOrValidateDisplay {
                let mut changed = Vec::new();
                for (&layer_id, &comp) in &state.layers {
                    if comp != Composition::CLIENT {
                        changed.push(ChangedCompositionLayer {
                            r#layer: layer_id,
                            r#composition: Composition::CLIENT,
                        });
                    }
                }
                if !changed.is_empty() {
                    results.push(CommandResultPayload::r#ChangedCompositionTypes(
                        ChangedCompositionTypes {
                            r#display: DISPLAY_ID,
                            r#layers: changed,
                        },
                    ));
                }
                if cmd.r#presentOrValidateDisplay {
                    results.push(CommandResultPayload::r#PresentOrValidateResult(
                        PresentOrValidate {
                            r#display: DISPLAY_ID,
                            r#result: PresentOrValidateResult::Validated,
                        },
                    ));
                }
            }

            if cmd.r#acceptDisplayChanges {
                for comp in state.layers.values_mut() {
                    *comp = Composition::CLIENT;
                }
            }

            if cmd.r#presentDisplay {
                state.present_count += 1;
                let count = state.present_count;
                // FramebufferSurface attaches this command's fence to the previous client target.
                let fence = state
                    .current_acquire_fence
                    .as_ref()
                    .map(|fd| presenter::dup_fd(fd.as_raw_fd()));
                let slot_and_fence = state
                    .current_slot
                    .zip(fence.map_or(Some(None), |fd| fd.map(Some)));

                if let Some(fence) = self.presenter.retire_previous(state.current_slot) {
                    results.push(CommandResultPayload::r#PresentFence(PresentFence {
                        r#display: DISPLAY_ID,
                        r#fence: Some(ParcelFileDescriptor::new(fence)),
                    }));
                }
                let presented = if let Some((slot, fence)) =
                    slot_and_fence.filter(|_| state.current_acquire_valid)
                {
                    self.presenter.present_slot(
                        slot,
                        1, // AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM
                        state.current_dataspace,
                        fence,
                    )
                } else {
                    false
                };
                if count <= 5 || count % 60 == 0 || (presented && count <= 30) {
                    println!(
                        "virtual_composer_present display={} frame={} layers={} presenter={}",
                        DISPLAY_ID,
                        count,
                        state.layers.len(),
                        presented
                    );
                }
                results.push(CommandResultPayload::r#ReleaseFences(ReleaseFences {
                    r#display: DISPLAY_ID,
                    r#layers: Vec::new(),
                }));
            }
        }

        Ok(results)
    }

    fn r#getActiveConfig(&self, display: i64) -> BinderResult<i32> {
        self.check_display(display)?;
        let (config, mode) = self.presenter.display_config();
        let mut state = self.state.lock().unwrap();
        state.queried_mode = mode;
        if state.current_slot.is_none() {
            state.client_target_mode = mode;
        }
        Ok(config)
    }

    fn r#getColorModes(&self, display: i64) -> BinderResult<Vec<ColorMode>> {
        self.check_display(display)?;
        Ok(vec![ColorMode::NATIVE])
    }

    fn r#getDataspaceSaturationMatrix(&self, _dataspace: Dataspace) -> BinderResult<Vec<f32>> {
        Ok(vec![
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    fn r#getDisplayAttribute(
        &self,
        display: i64,
        config: i32,
        attribute: DisplayAttribute,
    ) -> BinderResult<i32> {
        self.check_display(display)?;
        let (active_config, mode) = self.presenter.display_config();
        if config != active_config {
            return Err(service_error(EX_BAD_CONFIG));
        }
        match attribute {
            DisplayAttribute::WIDTH => Ok(mode.width),
            DisplayAttribute::HEIGHT => Ok(mode.height),
            DisplayAttribute::VSYNC_PERIOD => Ok(mode.period_ns),
            DisplayAttribute::DPI_X => Ok(DPI_MILLIS),
            DisplayAttribute::DPI_Y => Ok(DPI_MILLIS),
            DisplayAttribute::CONFIG_GROUP => Ok(0),
            _ => Err(service_error(EX_UNSUPPORTED)),
        }
    }

    fn r#getDisplayCapabilities(&self, display: i64) -> BinderResult<Vec<DisplayCapability>> {
        self.check_display(display)?;
        Ok(Vec::new())
    }

    fn r#getDisplayConfigs(&self, display: i64) -> BinderResult<Vec<i32>> {
        self.check_display(display)?;
        Ok(vec![self.presenter.display_config().0])
    }

    fn r#getDisplayConnectionType(&self, display: i64) -> BinderResult<DisplayConnectionType> {
        self.check_display(display)?;
        Ok(DisplayConnectionType::INTERNAL)
    }

    fn r#getDisplayIdentificationData(&self, display: i64) -> BinderResult<DisplayIdentification> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#getDisplayName(&self, display: i64) -> BinderResult<String> {
        self.check_display(display)?;
        Ok("SSAL Virtual Primary".into())
    }

    fn r#getDisplayVsyncPeriod(&self, display: i64) -> BinderResult<i32> {
        self.check_display(display)?;
        Ok(self.presenter.display_config().1.period_ns)
    }

    fn r#getDisplayedContentSample(
        &self,
        display: i64,
        _max_frames: i64,
        _timestamp: i64,
    ) -> BinderResult<DisplayContentSample> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#getDisplayedContentSamplingAttributes(
        &self,
        display: i64,
    ) -> BinderResult<DisplayContentSamplingAttributes> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#getDisplayPhysicalOrientation(&self, display: i64) -> BinderResult<Transform> {
        self.check_display(display)?;
        Ok(Transform::NONE)
    }

    fn r#getHdrCapabilities(&self, display: i64) -> BinderResult<HdrCapabilities> {
        self.check_display(display)?;
        Ok(HdrCapabilities::default())
    }

    fn r#getMaxVirtualDisplayCount(&self) -> BinderResult<i32> {
        Ok(0)
    }

    fn r#getPerFrameMetadataKeys(&self, display: i64) -> BinderResult<Vec<PerFrameMetadataKey>> {
        self.check_display(display)?;
        Ok(Vec::new())
    }

    fn r#getReadbackBufferAttributes(
        &self,
        display: i64,
    ) -> BinderResult<ReadbackBufferAttributes> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#getReadbackBufferFence(&self, display: i64) -> BinderResult<Option<ParcelFileDescriptor>> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#getRenderIntents(&self, display: i64, mode: ColorMode) -> BinderResult<Vec<RenderIntent>> {
        self.check_display(display)?;
        if mode != ColorMode::NATIVE {
            return Err(service_error(EX_UNSUPPORTED));
        }
        Ok(vec![RenderIntent::COLORIMETRIC])
    }

    fn r#getSupportedContentTypes(&self, display: i64) -> BinderResult<Vec<ContentType>> {
        self.check_display(display)?;
        Ok(Vec::new())
    }

    fn r#getDisplayDecorationSupport(
        &self,
        display: i64,
    ) -> BinderResult<Option<DisplayDecorationSupport>> {
        self.check_display(display)?;
        Ok(None)
    }

    fn r#registerCallback(&self, callback: &Strong<dyn IComposerCallback>) -> BinderResult<()> {
        let mut events = self.vsync_events.lock().unwrap();
        if events.is_none() {
            return Ok(());
        }
        let (config, _) = self.presenter.display_config();
        println!(
            "virtual_composer_hotplug display={} connected=true",
            DISPLAY_ID
        );
        callback.r#onHotplug(DISPLAY_ID, true)?;
        self.presenter
            .subscribe_display_changes(self.wake_vsync.clone());
        self.start_vsync_thread(events.take().unwrap(), callback.clone(), config);
        Ok(())
    }

    fn r#setActiveConfig(&self, display: i64, config: i32) -> BinderResult<()> {
        self.check_display(display)?;
        if config != self.presenter.display_config().0 {
            return Err(service_error(EX_BAD_CONFIG));
        }
        Ok(())
    }

    fn r#setActiveConfigWithConstraints(
        &self,
        display: i64,
        config: i32,
        _constraints: &VsyncPeriodChangeConstraints,
    ) -> BinderResult<VsyncPeriodChangeTimeline> {
        self.check_display(display)?;
        if config != self.presenter.display_config().0 {
            return Err(service_error(EX_BAD_CONFIG));
        }
        Ok(VsyncPeriodChangeTimeline {
            r#newVsyncAppliedTimeNanos: monotonic_ns(),
            r#refreshRequired: false,
            r#refreshTimeNanos: 0,
        })
    }

    fn r#setBootDisplayConfig(&self, display: i64, config: i32) -> BinderResult<()> {
        self.check_display(display)?;
        if config != self.presenter.display_config().0 {
            return Err(service_error(EX_BAD_CONFIG));
        }
        Ok(())
    }

    fn r#clearBootDisplayConfig(&self, display: i64) -> BinderResult<()> {
        self.check_display(display)?;
        Ok(())
    }

    fn r#getPreferredBootDisplayConfig(&self, display: i64) -> BinderResult<i32> {
        self.check_display(display)?;
        Ok(self.presenter.display_config().0)
    }

    fn r#setAutoLowLatencyMode(&self, display: i64, _on: bool) -> BinderResult<()> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#setClientTargetSlotCount(&self, display: i64, count: i32) -> BinderResult<()> {
        self.check_display(display)?;
        let mut state = self.state.lock().unwrap();
        state.client_target_slot_count = count;
        // SurfaceFlinger reserves slots again when it recreates the framebuffer queue.
        state.client_target_mode = state.queried_mode;
        state.current_slot = None;
        Ok(())
    }

    fn r#setColorMode(
        &self,
        display: i64,
        mode: ColorMode,
        _intent: RenderIntent,
    ) -> BinderResult<()> {
        self.check_display(display)?;
        if mode != ColorMode::NATIVE {
            return Err(service_error(EX_UNSUPPORTED));
        }
        self.state.lock().unwrap().color_mode = mode;
        Ok(())
    }

    fn r#setContentType(&self, display: i64, content_type: ContentType) -> BinderResult<()> {
        self.check_display(display)?;
        if content_type == ContentType::NONE {
            Ok(())
        } else {
            Err(service_error(EX_UNSUPPORTED))
        }
    }

    fn r#setDisplayedContentSamplingEnabled(
        &self,
        display: i64,
        _enable: bool,
        _component_mask: FormatColorComponent,
        _max_frames: i64,
    ) -> BinderResult<()> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#setPowerMode(&self, display: i64, mode: PowerMode) -> BinderResult<()> {
        self.check_display(display)?;
        self.state.lock().unwrap().power_mode = mode;
        println!("virtual_composer_power display={} mode={:?}", display, mode);
        Ok(())
    }

    fn r#setReadbackBuffer(
        &self,
        display: i64,
        _buffer: &NativeHandle,
        _release_fence: Option<&ParcelFileDescriptor>,
    ) -> BinderResult<()> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#setVsyncEnabled(&self, display: i64, enabled: bool) -> BinderResult<()> {
        self.check_display(display)?;
        let prev = {
            let mut guard = self.vsync.lock().unwrap();
            let prev = guard.enabled;
            guard.enabled = enabled;
            prev
        };
        if prev != enabled {
            let period_ns = self.presenter.display_config().1.period_ns;
            println!(
                "virtual_composer_vsync display={} enabled={} period_ns={}",
                display, enabled, period_ns
            );
        }
        let _ = self.wake_vsync.try_send(());
        Ok(())
    }

    fn r#setIdleTimerEnabled(&self, display: i64, _timeout_ms: i32) -> BinderResult<()> {
        self.check_display(display)?;
        Err(service_error(EX_UNSUPPORTED))
    }

    fn r#getOverlaySupport(&self) -> BinderResult<OverlayProperties> {
        Ok(OverlayProperties::default())
    }

    fn r#getHdrConversionCapabilities(&self) -> BinderResult<Vec<HdrConversionCapability>> {
        Ok(Vec::new())
    }

    fn r#setHdrConversionStrategy(&self, _strategy: &HdrConversionStrategy) -> BinderResult<Hdr> {
        Ok(Hdr::INVALID)
    }

    fn r#setRefreshRateChangedCallbackDebugEnabled(
        &self,
        display: i64,
        _enabled: bool,
    ) -> BinderResult<()> {
        self.check_display(display)?;
        Ok(())
    }
}

struct VirtualComposer {
    clients_created: AtomicU64,
    presenter: Arc<presenter::PresenterBridge>,
}

impl Interface for VirtualComposer {}

impl IComposer for VirtualComposer {
    fn r#createClient(&self) -> BinderResult<Strong<dyn IComposerClient>> {
        let count = self.clients_created.fetch_add(1, Ordering::AcqRel) + 1;
        println!("virtual_composer_create_client count={count}");
        Ok(BnComposerClient::new_binder(VirtualComposerClient::new(
            Arc::clone(&self.presenter),
        )))
    }

    fn r#getCapabilities(&self) -> BinderResult<Vec<Capability>> {
        Ok(vec![Capability::PRESENT_FENCE_IS_NOT_RELIABLE])
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.as_slice() {
        [_, mode, device, context] if mode == "serve" => {
            ssal_binder_service::init(device.parse()?, context)?;
        }
        [_, mode, device, hwbinder, context] if mode == "serve" => {
            let hw = if hwbinder == "none" {
                None
            } else {
                Some(hwbinder.parse()?)
            };
            ssal_binder_service::init_with_hwbinder(device.parse()?, hw, context)?;
        }
        _ => {
            return Err(
                "usage: ssal-virtual-composer serve <binder_rdev> [hwbinder_rdev|none] <context>"
                    .into(),
            );
        }
    }
    let presenter = Arc::new(presenter::PresenterBridge::start_from_env());
    let service = BnComposer::new_binder(VirtualComposer {
        clients_created: AtomicU64::new(0),
        presenter,
    });
    ssal_binder_service::register(HAL_SERVICE, service)?;
    ssal_binder_service::join()
}

#[cfg(test)]
mod tests {
    use super::{advance_vsync_deadline, host_vsync_deadline};

    #[test]
    fn vsync_deadline_preserves_target_timestamp_within_one_period_jitter() {
        let period = 8_333_333;
        let deadline = 1_000_000_000;
        let (ts, next) = advance_vsync_deadline(deadline, deadline + 1_500_000, period);
        assert_eq!(ts, deadline);
        assert_eq!(next, deadline + period);

        let (ts, next) = advance_vsync_deadline(deadline, deadline + period, period);
        assert_eq!(ts, deadline + period);
        assert_eq!(next, deadline + 2 * period);
    }

    #[test]
    fn host_vsync_stays_on_the_host_grid_and_skips_ticks_too_close_to_the_last_one() {
        let anchor = 1_000_000_000;
        let period = 8_333_333;
        let now = anchor + 3 * period + 100;
        assert_eq!(
            host_vsync_deadline(anchor, now, anchor, period),
            anchor + 4 * period,
        );
        assert_eq!(
            host_vsync_deadline(
                anchor,
                anchor + 4 * period - 100,
                anchor + 4 * period - 200,
                period,
            ),
            anchor + 5 * period,
        );
        assert_eq!(
            host_vsync_deadline(anchor, anchor - 2 * period - 100, 0, period),
            anchor - 2 * period,
        );
    }
}

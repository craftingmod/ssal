//! Binary `camera_metadata_t` builder for Android Camera AIDL HAL.

const METADATA_HEADER_SIZE: usize = 48;
const ENTRY_SIZE: usize = 16;
const CURRENT_METADATA_VERSION: u32 = 1;
const FLAG_SORTED: u32 = 1;

pub const TYPE_BYTE: u8 = 0;
pub const TYPE_INT32: u8 = 1;
pub const TYPE_FLOAT: u8 = 2;
pub const TYPE_INT64: u8 = 3;
pub const TYPE_DOUBLE: u8 = 4;
pub const TYPE_RATIONAL: u8 = 5;

// Camera metadata section start tags (AOSP camera_metadata_tags.h)
const ANDROID_COLOR_CORRECTION: u32 = 0 << 16;
const ANDROID_CONTROL: u32 = 1 << 16;
const ANDROID_FLASH: u32 = 4 << 16;
const ANDROID_FLASH_INFO: u32 = 5 << 16;
const ANDROID_JPEG: u32 = 7 << 16;
const ANDROID_LENS: u32 = 8 << 16;
const ANDROID_LENS_INFO: u32 = 9 << 16;
const ANDROID_REQUEST: u32 = 12 << 16;
const ANDROID_SCALER: u32 = 13 << 16;
const ANDROID_SENSOR: u32 = 14 << 16;
const ANDROID_SENSOR_INFO: u32 = 15 << 16;
const ANDROID_STATISTICS_INFO: u32 = 18 << 16;
const ANDROID_INFO: u32 = 21 << 16;
const ANDROID_SYNC: u32 = 23 << 16;

// Tags
pub const TAG_COLOR_CORRECTION_ABERRATION_MODE: u32 = ANDROID_COLOR_CORRECTION + 3;
pub const TAG_COLOR_CORRECTION_AVAILABLE_ABERRATION_MODES: u32 = ANDROID_COLOR_CORRECTION + 4;

pub const TAG_CONTROL_AE_ANTIBANDING_MODE: u32 = ANDROID_CONTROL;
pub const TAG_CONTROL_AE_EXPOSURE_COMPENSATION: u32 = ANDROID_CONTROL + 1;
pub const TAG_CONTROL_AE_LOCK: u32 = ANDROID_CONTROL + 2;
pub const TAG_CONTROL_AE_MODE: u32 = ANDROID_CONTROL + 3;
pub const TAG_CONTROL_AE_TARGET_FPS_RANGE: u32 = ANDROID_CONTROL + 5;
pub const TAG_CONTROL_AF_MODE: u32 = ANDROID_CONTROL + 7;
pub const TAG_CONTROL_AWB_LOCK: u32 = ANDROID_CONTROL + 10;
pub const TAG_CONTROL_AWB_MODE: u32 = ANDROID_CONTROL + 11;
pub const TAG_CONTROL_CAPTURE_INTENT: u32 = ANDROID_CONTROL + 13;
pub const TAG_CONTROL_EFFECT_MODE: u32 = ANDROID_CONTROL + 14;
pub const TAG_CONTROL_MODE: u32 = ANDROID_CONTROL + 15;
pub const TAG_CONTROL_SCENE_MODE: u32 = ANDROID_CONTROL + 16;
pub const TAG_CONTROL_VIDEO_STABILIZATION_MODE: u32 = ANDROID_CONTROL + 17;
pub const TAG_CONTROL_AE_AVAILABLE_ANTIBANDING_MODES: u32 = ANDROID_CONTROL + 18;
pub const TAG_CONTROL_AE_AVAILABLE_MODES: u32 = ANDROID_CONTROL + 19;
pub const TAG_CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES: u32 = ANDROID_CONTROL + 20;
pub const TAG_CONTROL_AE_COMPENSATION_RANGE: u32 = ANDROID_CONTROL + 21;
pub const TAG_CONTROL_AE_COMPENSATION_STEP: u32 = ANDROID_CONTROL + 22;
pub const TAG_CONTROL_AF_AVAILABLE_MODES: u32 = ANDROID_CONTROL + 23;
pub const TAG_CONTROL_AVAILABLE_EFFECTS: u32 = ANDROID_CONTROL + 24;
pub const TAG_CONTROL_AVAILABLE_SCENE_MODES: u32 = ANDROID_CONTROL + 25;
pub const TAG_CONTROL_AVAILABLE_VIDEO_STABILIZATION_MODES: u32 = ANDROID_CONTROL + 26;
pub const TAG_CONTROL_AWB_AVAILABLE_MODES: u32 = ANDROID_CONTROL + 27;
pub const TAG_CONTROL_AE_STATE: u32 = ANDROID_CONTROL + 31;
pub const TAG_CONTROL_AF_STATE: u32 = ANDROID_CONTROL + 32;
pub const TAG_CONTROL_AWB_STATE: u32 = ANDROID_CONTROL + 34;
pub const TAG_CONTROL_AVAILABLE_MODES: u32 = ANDROID_CONTROL + 38;
pub const TAG_CONTROL_ZOOM_RATIO: u32 = ANDROID_CONTROL + 47;
pub const TAG_CONTROL_ZOOM_RATIO_RANGE: u32 = ANDROID_CONTROL + 46;

pub const TAG_FLASH_MODE: u32 = ANDROID_FLASH + 2;
pub const TAG_FLASH_STATE: u32 = ANDROID_FLASH + 5;
pub const TAG_FLASH_INFO_AVAILABLE: u32 = ANDROID_FLASH_INFO;

pub const TAG_JPEG_ORIENTATION: u32 = ANDROID_JPEG + 3;
pub const TAG_JPEG_QUALITY: u32 = ANDROID_JPEG + 4;
pub const TAG_JPEG_THUMBNAIL_QUALITY: u32 = ANDROID_JPEG + 5;
pub const TAG_JPEG_THUMBNAIL_SIZE: u32 = ANDROID_JPEG + 6;
pub const TAG_JPEG_AVAILABLE_THUMBNAIL_SIZES: u32 = ANDROID_JPEG + 7;
pub const TAG_JPEG_MAX_SIZE: u32 = ANDROID_JPEG + 8;

pub const TAG_LENS_FOCAL_LENGTH: u32 = ANDROID_LENS + 2;
pub const TAG_LENS_STATE: u32 = ANDROID_LENS + 9;
pub const TAG_LENS_FACING: u32 = ANDROID_LENS + 5;
pub const TAG_LENS_INFO_AVAILABLE_FOCAL_LENGTHS: u32 = ANDROID_LENS_INFO + 2;

pub const TAG_REQUEST_MAX_NUM_OUTPUT_STREAMS: u32 = ANDROID_REQUEST + 6;
pub const TAG_REQUEST_PIPELINE_DEPTH: u32 = ANDROID_REQUEST + 9;
pub const TAG_REQUEST_PIPELINE_MAX_DEPTH: u32 = ANDROID_REQUEST + 10;
pub const TAG_REQUEST_PARTIAL_RESULT_COUNT: u32 = ANDROID_REQUEST + 11;
pub const TAG_REQUEST_AVAILABLE_CAPABILITIES: u32 = ANDROID_REQUEST + 12;
pub const TAG_REQUEST_AVAILABLE_REQUEST_KEYS: u32 = ANDROID_REQUEST + 13;
pub const TAG_REQUEST_AVAILABLE_RESULT_KEYS: u32 = ANDROID_REQUEST + 14;
pub const TAG_REQUEST_AVAILABLE_CHARACTERISTICS_KEYS: u32 = ANDROID_REQUEST + 15;

pub const TAG_SCALER_AVAILABLE_MAX_DIGITAL_ZOOM: u32 = ANDROID_SCALER + 4;
pub const TAG_SCALER_AVAILABLE_STREAM_CONFIGURATIONS: u32 = ANDROID_SCALER + 10;
pub const TAG_SCALER_AVAILABLE_MIN_FRAME_DURATIONS: u32 = ANDROID_SCALER + 11;
pub const TAG_SCALER_AVAILABLE_STALL_DURATIONS: u32 = ANDROID_SCALER + 12;
pub const TAG_SCALER_CROPPING_TYPE: u32 = ANDROID_SCALER + 13;

pub const TAG_SENSOR_ORIENTATION: u32 = ANDROID_SENSOR + 14;
pub const TAG_SENSOR_TIMESTAMP: u32 = ANDROID_SENSOR + 16;
pub const TAG_SENSOR_INFO_ACTIVE_ARRAY_SIZE: u32 = ANDROID_SENSOR_INFO;
pub const TAG_SENSOR_INFO_PIXEL_ARRAY_SIZE: u32 = ANDROID_SENSOR_INFO + 6;
pub const TAG_SENSOR_INFO_PHYSICAL_SIZE: u32 = ANDROID_SENSOR_INFO + 5;
pub const TAG_SENSOR_INFO_TIMESTAMP_SOURCE: u32 = ANDROID_SENSOR_INFO + 8;

pub const TAG_STATISTICS_INFO_MAX_FACE_COUNT: u32 = ANDROID_STATISTICS_INFO + 2;
pub const TAG_STATISTICS_INFO_AVAILABLE_FACE_DETECT_MODES: u32 = ANDROID_STATISTICS_INFO;

pub const TAG_INFO_SUPPORTED_HARDWARE_LEVEL: u32 = ANDROID_INFO;
pub const TAG_SYNC_MAX_LATENCY: u32 = ANDROID_SYNC + 1;

struct Entry {
    tag: u32,
    ty: u8,
    count: u32,
    bytes: Vec<u8>,
}

pub struct MetadataBuilder {
    entries: Vec<Entry>,
}

impl MetadataBuilder {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn add_u8(&mut self, tag: u32, values: &[u8]) {
        self.insert(tag, TYPE_BYTE, values.len() as u32, values.to_vec());
    }

    pub fn add_i32(&mut self, tag: u32, values: &[i32]) {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for v in values {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.insert(tag, TYPE_INT32, values.len() as u32, bytes);
    }

    pub fn add_f32(&mut self, tag: u32, values: &[f32]) {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for v in values {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.insert(tag, TYPE_FLOAT, values.len() as u32, bytes);
    }

    pub fn add_i64(&mut self, tag: u32, values: &[i64]) {
        let mut bytes = Vec::with_capacity(values.len() * 8);
        for v in values {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.insert(tag, TYPE_INT64, values.len() as u32, bytes);
    }

    pub fn add_rational(&mut self, tag: u32, values: &[(i32, i32)]) {
        let mut bytes = Vec::with_capacity(values.len() * 8);
        for (num, den) in values {
            bytes.extend_from_slice(&num.to_le_bytes());
            bytes.extend_from_slice(&den.to_le_bytes());
        }
        self.insert(tag, TYPE_RATIONAL, values.len() as u32, bytes);
    }

    fn insert(&mut self, tag: u32, ty: u8, count: u32, bytes: Vec<u8>) {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.tag == tag) {
            existing.ty = ty;
            existing.count = count;
            existing.bytes = bytes;
        } else {
            self.entries.push(Entry {
                tag,
                ty,
                count,
                bytes,
            });
        }
    }

    pub fn build(mut self) -> Vec<u8> {
        self.entries.sort_by_key(|e| e.tag);
        let entry_count = self.entries.len();
        let entries_offset = METADATA_HEADER_SIZE;
        let data_offset = entries_offset + entry_count * ENTRY_SIZE;

        let mut data = Vec::new();
        let mut encoded_entries = Vec::with_capacity(entry_count * ENTRY_SIZE);

        for entry in &self.entries {
            encoded_entries.extend_from_slice(&entry.tag.to_le_bytes());
            encoded_entries.extend_from_slice(&entry.count.to_le_bytes());
            if entry.bytes.len() <= 4 {
                let mut inline = [0u8; 4];
                inline[..entry.bytes.len()].copy_from_slice(&entry.bytes);
                encoded_entries.extend_from_slice(&inline);
            } else {
                while data.len() % 8 != 0 {
                    data.push(0);
                }
                let offset = data.len() as u32;
                data.extend_from_slice(&entry.bytes);
                encoded_entries.extend_from_slice(&offset.to_le_bytes());
            }
            encoded_entries.push(entry.ty);
            encoded_entries.extend_from_slice(&[0u8; 3]);
        }
        while data.len() % 8 != 0 {
            data.push(0);
        }

        let data_count = data.len() as u32;
        let total_size = (data_offset + data.len()) as u32;

        let mut out = Vec::with_capacity(total_size as usize);
        out.extend_from_slice(&total_size.to_le_bytes());
        out.extend_from_slice(&CURRENT_METADATA_VERSION.to_le_bytes());
        out.extend_from_slice(&FLAG_SORTED.to_le_bytes());
        out.extend_from_slice(&(entry_count as u32).to_le_bytes());
        out.extend_from_slice(&(entry_count as u32).to_le_bytes());
        out.extend_from_slice(&(entries_offset as u32).to_le_bytes());
        out.extend_from_slice(&data_count.to_le_bytes());
        out.extend_from_slice(&data_count.to_le_bytes());
        out.extend_from_slice(&(data_offset as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // alignment padding for vendor_id
        out.extend_from_slice(&0u64.to_le_bytes()); // vendor_id
        out.extend_from_slice(&encoded_entries);
        out.extend_from_slice(&data);
        out
    }
}

pub fn find_i32_tag(meta: &[u8], target_tag: u32) -> Option<i32> {
    if meta.len() < METADATA_HEADER_SIZE {
        return None;
    }
    let entry_count = u32::from_le_bytes(meta[12..16].try_into().ok()?) as usize;
    let entries_start = u32::from_le_bytes(meta[20..24].try_into().ok()?) as usize;
    let data_start = u32::from_le_bytes(meta[32..36].try_into().ok()?) as usize;
    if entries_start < METADATA_HEADER_SIZE || entries_start > meta.len() {
        return None;
    }
    for i in 0..entry_count {
        let off = entries_start.checked_add(i.checked_mul(ENTRY_SIZE)?)?;
        if off + ENTRY_SIZE > meta.len() {
            break;
        }
        let tag = u32::from_le_bytes(meta[off..off + 4].try_into().ok()?);
        if tag != target_tag {
            continue;
        }
        let count = u32::from_le_bytes(meta[off + 4..off + 8].try_into().ok()?) as usize;
        let ty = meta[off + 12];
        if ty != TYPE_INT32 || count == 0 {
            return None;
        }
        if count == 1 {
            return Some(i32::from_le_bytes(meta[off + 8..off + 12].try_into().ok()?));
        }
        let data_off = u32::from_le_bytes(meta[off + 8..off + 12].try_into().ok()?) as usize;
        let val_off = data_start.checked_add(data_off)?;
        if val_off + 4 > meta.len() {
            return None;
        }
        return Some(i32::from_le_bytes(meta[val_off..val_off + 4].try_into().ok()?));
    }
    None
}

pub struct StaticCameraProfile<'a> {
    pub facing_front: bool,
    pub orientation: i32,
    pub active_w: u32,
    pub active_h: u32,
    pub phys_w_mm: f32,
    pub phys_h_mm: f32,
    pub yuv_sizes: &'a [(u32, u32)],
    pub jpeg_sizes: &'a [(u32, u32)],
    pub jpeg_max_size: i32,
}

pub fn build_static_characteristics(facing_front: bool, orientation: i32) -> Vec<u8> {
    let default_sizes = [(1280, 720), (640, 480)];
    build_static_characteristics_for_profile(&StaticCameraProfile {
        facing_front,
        orientation,
        active_w: 1280,
        active_h: 720,
        phys_w_mm: 4.8,
        phys_h_mm: 2.7,
        yuv_sizes: &default_sizes,
        jpeg_sizes: &default_sizes,
        jpeg_max_size: 2 * 1024 * 1024,
    })
}

pub fn build_static_characteristics_for_profile(profile: &StaticCameraProfile<'_>) -> Vec<u8> {
    let mut b = MetadataBuilder::new();
    let active_w = profile.active_w.max(16) as i32;
    let active_h = profile.active_h.max(16) as i32;
    let default_sizes = [(1280u32, 720u32), (640, 480)];
    let yuv_sizes = if profile.yuv_sizes.is_empty() {
        &default_sizes[..]
    } else {
        profile.yuv_sizes
    };
    let jpeg_sizes = if profile.jpeg_sizes.is_empty() {
        &default_sizes[..]
    } else {
        profile.jpeg_sizes
    };

    // LENS_FACING: FRONT = 0, BACK = 1
    b.add_u8(TAG_LENS_FACING, &[if profile.facing_front { 0 } else { 1 }]);
    b.add_i32(TAG_SENSOR_ORIENTATION, &[profile.orientation]);
    // LIMITED = 0
    b.add_u8(TAG_INFO_SUPPORTED_HARDWARE_LEVEL, &[0]);

    // Sensor array & active array
    b.add_i32(TAG_SENSOR_INFO_PIXEL_ARRAY_SIZE, &[active_w, active_h]);
    b.add_i32(TAG_SENSOR_INFO_ACTIVE_ARRAY_SIZE, &[0, 0, active_w, active_h]);
    b.add_f32(TAG_SENSOR_INFO_PHYSICAL_SIZE, &[profile.phys_w_mm, profile.phys_h_mm]);
    b.add_u8(TAG_SENSOR_INFO_TIMESTAMP_SOURCE, &[1]); // REALTIME / UNKNOWN=0, REALTIME=1

    // Stream configurations: [format, width, height, output(0)/input(1)]
    // Formats: BLOB = 0x21 (33), IMPLEMENTATION_DEFINED = 0x22 (34), YCbCr_420_888 = 0x23 (35)
    let mut configs = Vec::with_capacity((yuv_sizes.len() * 2 + jpeg_sizes.len()) * 4);
    let mut min_durations = Vec::with_capacity((yuv_sizes.len() * 2 + jpeg_sizes.len()) * 4);
    let mut stall_durations = Vec::with_capacity((yuv_sizes.len() * 2 + jpeg_sizes.len()) * 4);

    for &(w, h) in yuv_sizes {
        for fmt in [0x22i32, 0x23i32] {
            configs.extend_from_slice(&[fmt, w as i32, h as i32, 0]);
            min_durations.extend_from_slice(&[fmt as i64, w as i64, h as i64, 33_333_333]);
            stall_durations.extend_from_slice(&[fmt as i64, w as i64, h as i64, 0]);
        }
    }
    for &(w, h) in jpeg_sizes {
        configs.extend_from_slice(&[0x21, w as i32, h as i32, 0]);
        min_durations.extend_from_slice(&[0x21, w as i64, h as i64, 33_333_333]);
        stall_durations.extend_from_slice(&[0x21, w as i64, h as i64, 100_000_000]);
    }
    b.add_i32(TAG_SCALER_AVAILABLE_STREAM_CONFIGURATIONS, &configs);
    b.add_i64(TAG_SCALER_AVAILABLE_MIN_FRAME_DURATIONS, &min_durations);
    b.add_i64(TAG_SCALER_AVAILABLE_STALL_DURATIONS, &stall_durations);
    b.add_f32(TAG_SCALER_AVAILABLE_MAX_DIGITAL_ZOOM, &[4.0]);
    b.add_u8(TAG_SCALER_CROPPING_TYPE, &[0]); // CENTER_ONLY

    // Control
    b.add_u8(TAG_CONTROL_AVAILABLE_MODES, &[0, 1]); // OFF, AUTO
    b.add_u8(TAG_CONTROL_AE_AVAILABLE_MODES, &[1]); // ON
    b.add_u8(TAG_CONTROL_AE_AVAILABLE_ANTIBANDING_MODES, &[0, 3]); // OFF, AUTO
    b.add_i32(TAG_CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES, &[15, 30, 30, 30]);
    b.add_i32(TAG_CONTROL_AE_COMPENSATION_RANGE, &[0, 0]);
    b.add_rational(TAG_CONTROL_AE_COMPENSATION_STEP, &[(0, 1)]);
    b.add_u8(TAG_CONTROL_AF_AVAILABLE_MODES, &[0, 1, 4]); // OFF, AUTO, CONTINUOUS_PICTURE
    b.add_u8(TAG_CONTROL_AWB_AVAILABLE_MODES, &[1]); // AUTO
    b.add_u8(TAG_CONTROL_AVAILABLE_EFFECTS, &[0]); // OFF
    b.add_u8(TAG_CONTROL_AVAILABLE_SCENE_MODES, &[0]); // DISABLED
    b.add_u8(TAG_CONTROL_AVAILABLE_VIDEO_STABILIZATION_MODES, &[0]); // OFF
    b.add_f32(TAG_CONTROL_ZOOM_RATIO_RANGE, &[1.0, 4.0]);

    // Color correction & Statistics
    b.add_u8(TAG_COLOR_CORRECTION_AVAILABLE_ABERRATION_MODES, &[0]); // OFF
    b.add_u8(TAG_STATISTICS_INFO_AVAILABLE_FACE_DETECT_MODES, &[0]); // OFF
    b.add_i32(TAG_STATISTICS_INFO_MAX_FACE_COUNT, &[0]);

    // Flash & Lens
    b.add_u8(TAG_FLASH_INFO_AVAILABLE, &[0]); // FALSE
    b.add_f32(TAG_LENS_INFO_AVAILABLE_FOCAL_LENGTHS, &[3.5]);

    // JPEG
    b.add_i32(TAG_JPEG_AVAILABLE_THUMBNAIL_SIZES, &[0, 0, 320, 240]);
    b.add_i32(TAG_JPEG_MAX_SIZE, &[profile.jpeg_max_size.max(512 * 1024)]);

    // Request capabilities
    b.add_u8(TAG_REQUEST_AVAILABLE_CAPABILITIES, &[0]); // BACKWARD_COMPATIBLE
    b.add_i32(TAG_REQUEST_MAX_NUM_OUTPUT_STREAMS, &[0, 2, 1]); // raw=0, proc=2, stall=1
    b.add_u8(TAG_REQUEST_PIPELINE_MAX_DEPTH, &[4]);
    b.add_i32(TAG_REQUEST_PARTIAL_RESULT_COUNT, &[1]);
    b.add_i32(TAG_SYNC_MAX_LATENCY, &[-1]); // UNKNOWN

    let req_keys: &[i32] = &[
        TAG_COLOR_CORRECTION_ABERRATION_MODE as i32,
        TAG_CONTROL_AE_ANTIBANDING_MODE as i32,
        TAG_CONTROL_AE_EXPOSURE_COMPENSATION as i32,
        TAG_CONTROL_AE_LOCK as i32,
        TAG_CONTROL_AE_MODE as i32,
        TAG_CONTROL_AE_TARGET_FPS_RANGE as i32,
        TAG_CONTROL_AF_MODE as i32,
        TAG_CONTROL_AWB_LOCK as i32,
        TAG_CONTROL_AWB_MODE as i32,
        TAG_CONTROL_CAPTURE_INTENT as i32,
        TAG_CONTROL_EFFECT_MODE as i32,
        TAG_CONTROL_MODE as i32,
        TAG_CONTROL_SCENE_MODE as i32,
        TAG_CONTROL_VIDEO_STABILIZATION_MODE as i32,
        TAG_CONTROL_ZOOM_RATIO as i32,
        TAG_FLASH_MODE as i32,
        TAG_JPEG_ORIENTATION as i32,
        TAG_JPEG_QUALITY as i32,
        TAG_JPEG_THUMBNAIL_QUALITY as i32,
        TAG_JPEG_THUMBNAIL_SIZE as i32,
        TAG_LENS_FOCAL_LENGTH as i32,
    ];
    b.add_i32(TAG_REQUEST_AVAILABLE_REQUEST_KEYS, req_keys);

    let res_keys: &[i32] = &[
        TAG_COLOR_CORRECTION_ABERRATION_MODE as i32,
        TAG_CONTROL_AE_ANTIBANDING_MODE as i32,
        TAG_CONTROL_AE_EXPOSURE_COMPENSATION as i32,
        TAG_CONTROL_AE_LOCK as i32,
        TAG_CONTROL_AE_MODE as i32,
        TAG_CONTROL_AE_STATE as i32,
        TAG_CONTROL_AE_TARGET_FPS_RANGE as i32,
        TAG_CONTROL_AF_MODE as i32,
        TAG_CONTROL_AF_STATE as i32,
        TAG_CONTROL_AWB_LOCK as i32,
        TAG_CONTROL_AWB_MODE as i32,
        TAG_CONTROL_AWB_STATE as i32,
        TAG_CONTROL_CAPTURE_INTENT as i32,
        TAG_CONTROL_EFFECT_MODE as i32,
        TAG_CONTROL_MODE as i32,
        TAG_CONTROL_SCENE_MODE as i32,
        TAG_CONTROL_VIDEO_STABILIZATION_MODE as i32,
        TAG_CONTROL_ZOOM_RATIO as i32,
        TAG_FLASH_MODE as i32,
        TAG_FLASH_STATE as i32,
        TAG_JPEG_ORIENTATION as i32,
        TAG_JPEG_QUALITY as i32,
        TAG_JPEG_THUMBNAIL_QUALITY as i32,
        TAG_JPEG_THUMBNAIL_SIZE as i32,
        TAG_LENS_FOCAL_LENGTH as i32,
        TAG_LENS_STATE as i32,
        TAG_REQUEST_PIPELINE_DEPTH as i32,
        TAG_SENSOR_TIMESTAMP as i32,
    ];
    b.add_i32(TAG_REQUEST_AVAILABLE_RESULT_KEYS, res_keys);

    let char_keys: &[i32] = &[
        TAG_COLOR_CORRECTION_AVAILABLE_ABERRATION_MODES as i32,
        TAG_CONTROL_AE_AVAILABLE_ANTIBANDING_MODES as i32,
        TAG_CONTROL_AE_AVAILABLE_MODES as i32,
        TAG_CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES as i32,
        TAG_CONTROL_AE_COMPENSATION_RANGE as i32,
        TAG_CONTROL_AE_COMPENSATION_STEP as i32,
        TAG_CONTROL_AF_AVAILABLE_MODES as i32,
        TAG_CONTROL_AVAILABLE_EFFECTS as i32,
        TAG_CONTROL_AVAILABLE_MODES as i32,
        TAG_CONTROL_AVAILABLE_SCENE_MODES as i32,
        TAG_CONTROL_AVAILABLE_VIDEO_STABILIZATION_MODES as i32,
        TAG_CONTROL_AWB_AVAILABLE_MODES as i32,
        TAG_CONTROL_ZOOM_RATIO_RANGE as i32,
        TAG_FLASH_INFO_AVAILABLE as i32,
        TAG_INFO_SUPPORTED_HARDWARE_LEVEL as i32,
        TAG_JPEG_AVAILABLE_THUMBNAIL_SIZES as i32,
        TAG_JPEG_MAX_SIZE as i32,
        TAG_LENS_FACING as i32,
        TAG_LENS_INFO_AVAILABLE_FOCAL_LENGTHS as i32,
        TAG_REQUEST_AVAILABLE_CAPABILITIES as i32,
        TAG_REQUEST_MAX_NUM_OUTPUT_STREAMS as i32,
        TAG_REQUEST_PARTIAL_RESULT_COUNT as i32,
        TAG_REQUEST_PIPELINE_MAX_DEPTH as i32,
        TAG_SCALER_AVAILABLE_MAX_DIGITAL_ZOOM as i32,
        TAG_SCALER_AVAILABLE_MIN_FRAME_DURATIONS as i32,
        TAG_SCALER_AVAILABLE_STALL_DURATIONS as i32,
        TAG_SCALER_AVAILABLE_STREAM_CONFIGURATIONS as i32,
        TAG_SCALER_CROPPING_TYPE as i32,
        TAG_SENSOR_INFO_ACTIVE_ARRAY_SIZE as i32,
        TAG_SENSOR_ORIENTATION as i32,
        TAG_SENSOR_INFO_PHYSICAL_SIZE as i32,
        TAG_SENSOR_INFO_PIXEL_ARRAY_SIZE as i32,
        TAG_SENSOR_INFO_TIMESTAMP_SOURCE as i32,
        TAG_STATISTICS_INFO_AVAILABLE_FACE_DETECT_MODES as i32,
        TAG_STATISTICS_INFO_MAX_FACE_COUNT as i32,
        TAG_SYNC_MAX_LATENCY as i32,
    ];
    b.add_i32(TAG_REQUEST_AVAILABLE_CHARACTERISTICS_KEYS, char_keys);

    b.build()
}

pub fn build_default_request_settings(template: i32) -> Vec<u8> {
    let mut b = MetadataBuilder::new();
    let intent = match template {
        2 => 2, // STILL_CAPTURE
        3 => 3, // VIDEO_RECORD
        4 => 4, // VIDEO_SNAPSHOT
        5 => 5, // ZERO_SHUTTER_LAG
        6 => 6, // MANUAL
        _ => 1, // PREVIEW
    };
    let af_mode = match template {
        3 | 4 => 3, // CONTINUOUS_VIDEO
        _ => 4,     // CONTINUOUS_PICTURE
    };
    b.add_u8(TAG_COLOR_CORRECTION_ABERRATION_MODE, &[0]);
    b.add_u8(TAG_CONTROL_AE_ANTIBANDING_MODE, &[3]); // AUTO
    b.add_i32(TAG_CONTROL_AE_EXPOSURE_COMPENSATION, &[0]);
    b.add_u8(TAG_CONTROL_AE_LOCK, &[0]);
    b.add_u8(TAG_CONTROL_AE_MODE, &[1]); // ON
    b.add_i32(TAG_CONTROL_AE_TARGET_FPS_RANGE, &[15, 30]);
    b.add_u8(TAG_CONTROL_AF_MODE, &[af_mode]);
    b.add_u8(TAG_CONTROL_AWB_LOCK, &[0]);
    b.add_u8(TAG_CONTROL_AWB_MODE, &[1]); // AUTO
    b.add_u8(TAG_CONTROL_CAPTURE_INTENT, &[intent]);
    b.add_u8(TAG_CONTROL_EFFECT_MODE, &[0]);
    b.add_u8(TAG_CONTROL_MODE, &[1]); // AUTO
    b.add_u8(TAG_CONTROL_SCENE_MODE, &[0]);
    b.add_u8(TAG_CONTROL_VIDEO_STABILIZATION_MODE, &[0]);
    b.add_f32(TAG_CONTROL_ZOOM_RATIO, &[1.0]);
    b.add_u8(TAG_FLASH_MODE, &[0]);
    b.add_i32(TAG_JPEG_ORIENTATION, &[0]);
    b.add_u8(TAG_JPEG_QUALITY, &[85]);
    b.add_u8(TAG_JPEG_THUMBNAIL_QUALITY, &[85]);
    b.add_i32(TAG_JPEG_THUMBNAIL_SIZE, &[0, 0]);
    b.add_f32(TAG_LENS_FOCAL_LENGTH, &[3.5]);
    b.build()
}

pub fn build_capture_result(timestamp_ns: i64) -> Vec<u8> {
    let mut b = MetadataBuilder::new();
    b.add_u8(TAG_COLOR_CORRECTION_ABERRATION_MODE, &[0]);
    b.add_u8(TAG_CONTROL_AE_ANTIBANDING_MODE, &[3]);
    b.add_i32(TAG_CONTROL_AE_EXPOSURE_COMPENSATION, &[0]);
    b.add_u8(TAG_CONTROL_AE_LOCK, &[0]);
    b.add_u8(TAG_CONTROL_AE_MODE, &[1]);
    b.add_u8(TAG_CONTROL_AE_STATE, &[2]); // CONVERGED
    b.add_i32(TAG_CONTROL_AE_TARGET_FPS_RANGE, &[15, 30]);
    b.add_u8(TAG_CONTROL_AF_MODE, &[4]); // CONTINUOUS_PICTURE
    b.add_u8(TAG_CONTROL_AF_STATE, &[2]); // PASSIVE_FOCUSED
    b.add_u8(TAG_CONTROL_AWB_LOCK, &[0]);
    b.add_u8(TAG_CONTROL_AWB_MODE, &[1]);
    b.add_u8(TAG_CONTROL_AWB_STATE, &[2]); // CONVERGED
    b.add_u8(TAG_CONTROL_CAPTURE_INTENT, &[1]);
    b.add_u8(TAG_CONTROL_EFFECT_MODE, &[0]);
    b.add_u8(TAG_CONTROL_MODE, &[1]);
    b.add_u8(TAG_CONTROL_SCENE_MODE, &[0]);
    b.add_u8(TAG_CONTROL_VIDEO_STABILIZATION_MODE, &[0]);
    b.add_f32(TAG_CONTROL_ZOOM_RATIO, &[1.0]);
    b.add_u8(TAG_FLASH_MODE, &[0]);
    b.add_u8(TAG_FLASH_STATE, &[0]); // UNAVAILABLE
    b.add_i32(TAG_JPEG_ORIENTATION, &[0]);
    b.add_u8(TAG_JPEG_QUALITY, &[85]);
    b.add_u8(TAG_JPEG_THUMBNAIL_QUALITY, &[85]);
    b.add_i32(TAG_JPEG_THUMBNAIL_SIZE, &[0, 0]);
    b.add_f32(TAG_LENS_FOCAL_LENGTH, &[3.5]);
    b.add_u8(TAG_LENS_STATE, &[0]); // STATIONARY
    b.add_u8(TAG_REQUEST_PIPELINE_DEPTH, &[1]);
    b.add_i64(TAG_SENSOR_TIMESTAMP, &[timestamp_ns]);
    b.build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_u32(buf: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
    }

    #[test]
    fn static_characteristics_header_and_sorted_entries() {
        let bytes = build_static_characteristics(false, 90);
        let size = read_u32(&bytes, 0) as usize;
        assert_eq!(size, bytes.len());
        assert_eq!(read_u32(&bytes, 4), CURRENT_METADATA_VERSION);
        assert_eq!(read_u32(&bytes, 8), FLAG_SORTED);
        let entry_count = read_u32(&bytes, 12) as usize;
        let entries_offset = read_u32(&bytes, 20) as usize;
        let data_count = read_u32(&bytes, 24) as usize;
        let data_offset = read_u32(&bytes, 32) as usize;

        assert_eq!(entries_offset, METADATA_HEADER_SIZE);
        assert_eq!(data_offset, entries_offset + entry_count * ENTRY_SIZE);
        assert_eq!(size, data_offset + data_count);

        let mut prev_tag = None;
        for i in 0..entry_count {
            let off = entries_offset + i * ENTRY_SIZE;
            let tag = read_u32(&bytes, off);
            if let Some(prev) = prev_tag {
                assert!(prev < tag, "tags not strictly sorted: {prev:#x} >= {tag:#x}");
            }
            prev_tag = Some(tag);
        }
    }

    #[test]
    fn static_characteristics_encode_camera_framework_tags() {
        for (front, facing) in [(true, 0), (false, 1)] {
            let bytes = build_static_characteristics(front, 90);
            let entries_offset = read_u32(&bytes, 20) as usize;
            let data_offset = read_u32(&bytes, 32) as usize;
            let entries = &bytes[entries_offset..data_offset];
            for (tag, values) in [
                (0x10026, &[0, 1][..]), // CONTROL_AVAILABLE_MODES
                (0x80005, &[facing][..]), // LENS_FACING
                (0xc000c, &[0][..]), // REQUEST_AVAILABLE_CAPABILITIES: BACKWARD_COMPATIBLE
            ] {
                let entry = entries
                    .chunks_exact(ENTRY_SIZE)
                    .find(|entry| read_u32(entry, 0) == tag)
                    .unwrap_or_else(|| panic!("missing AOSP metadata tag {tag:#x}"));
                assert_eq!(read_u32(entry, 4) as usize, values.len());
                assert_eq!(entry[12], 0); // TYPE_BYTE
                assert_eq!(&entry[8..8 + values.len()], values);
            }
        }
    }

    #[test]
    fn inline_and_out_of_line_encoding() {
        let mut b = MetadataBuilder::new();
        b.add_u8(10, &[7]);
        b.add_i32(5, &[100, 200]);
        let bytes = b.build();
        let entries_offset = read_u32(&bytes, 20) as usize;
        let data_offset = read_u32(&bytes, 32) as usize;

        // First sorted entry is tag 5 (8 bytes -> out-of-line at offset 0)
        assert_eq!(read_u32(&bytes, entries_offset), 5);
        assert_eq!(read_u32(&bytes, entries_offset + 8), 0);
        assert_eq!(read_u32(&bytes, data_offset), 100);
        assert_eq!(read_u32(&bytes, data_offset + 4), 200);

        // Second sorted entry is tag 10 (1 byte -> inline)
        assert_eq!(read_u32(&bytes, entries_offset + ENTRY_SIZE), 10);
        assert_eq!(bytes[entries_offset + ENTRY_SIZE + 8], 7);
    }

    #[test]
    fn find_i32_tag_reads_jpeg_orientation() {
        let defaults = build_default_request_settings(2);
        assert_eq!(find_i32_tag(&defaults, TAG_JPEG_ORIENTATION), Some(0));

        let mut b = MetadataBuilder::new();
        b.add_i32(TAG_JPEG_ORIENTATION, &[90]);
        let bytes = b.build();
        assert_eq!(find_i32_tag(&bytes, TAG_JPEG_ORIENTATION), Some(90));

        let mut b2 = MetadataBuilder::new();
        b2.add_i32(TAG_JPEG_ORIENTATION, &[270]);
        let bytes2 = b2.build();
        assert_eq!(find_i32_tag(&bytes2, TAG_JPEG_ORIENTATION), Some(270));
    }
}

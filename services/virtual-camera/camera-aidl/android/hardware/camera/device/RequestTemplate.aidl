package android.hardware.camera.device;
@Backing(type="int") @VintfStability
enum RequestTemplate {
  PREVIEW = 1,
  STILL_CAPTURE = 2,
  VIDEO_RECORD = 3,
  VIDEO_SNAPSHOT = 4,
  ZERO_SHUTTER_LAG = 5,
  MANUAL = 6,
  VENDOR_TEMPLATE_START = 0x40000000,
}

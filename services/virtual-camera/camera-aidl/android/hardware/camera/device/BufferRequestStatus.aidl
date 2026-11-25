package android.hardware.camera.device;
@Backing(type="int") @VintfStability
enum BufferRequestStatus {
  OK = 0,
  FAILED_PARTIAL = 1,
  FAILED_CONFIGURING = 2,
  FAILED_ILLEGAL_ARGUMENTS = 3,
  FAILED_UNKNOWN = 4,
}

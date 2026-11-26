package android.hardware.camera.common;
@Backing(type="int") @VintfStability
enum Status {
  OK = 0,
  ILLEGAL_ARGUMENT = 1,
  CAMERA_IN_USE = 2,
  MAX_CAMERAS_IN_USE = 3,
  OPERATION_NOT_SUPPORTED = 4,
  CAMERA_DISCONNECTED = 5,
  INTERNAL_ERROR = 6,
}

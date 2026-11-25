package android.hardware.camera.device;
@VintfStability
parcelable ErrorMsg {
  int frameNumber;
  long errorStreamId;
  android.hardware.camera.device.ErrorCode errorCode;
}

package android.hardware.camera.device;
@VintfStability
parcelable StreamBuffer {
  int streamId;
  long bufferId;
  android.hardware.common.NativeHandle buffer;
  android.hardware.camera.device.BufferStatus status;
  android.hardware.common.NativeHandle acquireFence;
  android.hardware.common.NativeHandle releaseFence;
}

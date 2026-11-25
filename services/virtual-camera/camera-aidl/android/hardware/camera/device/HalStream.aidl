package android.hardware.camera.device;
@VintfStability
parcelable HalStream {
  int id;
  android.hardware.graphics.common.PixelFormat overrideFormat;
  android.hardware.graphics.common.BufferUsage producerUsage;
  android.hardware.graphics.common.BufferUsage consumerUsage;
  int maxBuffers;
  android.hardware.graphics.common.Dataspace overrideDataSpace;
  @utf8InCpp String physicalCameraId;
  boolean supportOffline;
}

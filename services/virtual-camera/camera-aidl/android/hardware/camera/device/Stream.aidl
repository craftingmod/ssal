package android.hardware.camera.device;
@VintfStability
parcelable Stream {
  int id;
  android.hardware.camera.device.StreamType streamType;
  int width;
  int height;
  android.hardware.graphics.common.PixelFormat format;
  android.hardware.graphics.common.BufferUsage usage;
  android.hardware.graphics.common.Dataspace dataSpace;
  android.hardware.camera.device.StreamRotation rotation;
  @utf8InCpp String physicalCameraId;
  int bufferSize;
  int groupId = -1;
  android.hardware.camera.metadata.SensorPixelMode[] sensorPixelModesUsed;
  long dynamicRangeProfile;
  long streamUseCase;
}

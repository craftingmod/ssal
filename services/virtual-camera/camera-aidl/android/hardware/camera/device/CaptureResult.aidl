package android.hardware.camera.device;
@VintfStability
parcelable CaptureResult {
  int frameNumber;
  long fmqResultSize;
  android.hardware.camera.device.CameraMetadata result;
  android.hardware.camera.device.StreamBuffer[] outputBuffers;
  android.hardware.camera.device.StreamBuffer inputBuffer;
  int partialResult;
  android.hardware.camera.device.PhysicalCameraMetadata[] physicalCameraMetadata;
}

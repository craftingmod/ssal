package android.hardware.camera.device;
@VintfStability
parcelable CaptureRequest {
  int frameNumber;
  long fmqSettingsSize;
  android.hardware.camera.device.CameraMetadata settings;
  android.hardware.camera.device.StreamBuffer inputBuffer;
  android.hardware.camera.device.StreamBuffer[] outputBuffers;
  android.hardware.camera.device.PhysicalCameraSetting[] physicalCameraSettings;
  int inputWidth;
  int inputHeight;
}

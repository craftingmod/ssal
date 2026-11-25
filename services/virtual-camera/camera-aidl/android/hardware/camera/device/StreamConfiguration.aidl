package android.hardware.camera.device;
@VintfStability
parcelable StreamConfiguration {
  android.hardware.camera.device.Stream[] streams;
  android.hardware.camera.device.StreamConfigurationMode operationMode;
  android.hardware.camera.device.CameraMetadata sessionParams;
  int streamConfigCounter;
  boolean multiResolutionInputImage;
}

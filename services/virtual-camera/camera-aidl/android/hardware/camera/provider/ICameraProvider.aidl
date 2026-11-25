package android.hardware.camera.provider;
@VintfStability
interface ICameraProvider {
  void setCallback(in android.hardware.camera.provider.ICameraProviderCallback callback);
  android.hardware.camera.common.VendorTagSection[] getVendorTags();
  @utf8InCpp String[] getCameraIdList();
  boolean isSetTorchModeSupported();
  android.hardware.camera.device.ICameraDevice getCameraDeviceInterface(
      in @utf8InCpp String cameraDeviceName);
  void notifyDeviceStateChange(in long newState);
  android.hardware.camera.provider.ConcurrentCameraIdCombination[] getConcurrentCameraIds();
  boolean isConcurrentStreamCombinationSupported(
      in android.hardware.camera.provider.CameraIdAndStreamCombination[] combinations);
}

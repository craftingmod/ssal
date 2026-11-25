package android.hardware.camera.device;
@VintfStability
interface ICameraDevice {
  android.hardware.camera.device.CameraMetadata getCameraCharacteristics();
  android.hardware.camera.device.CameraMetadata getPhysicalCameraCharacteristics(
      in @utf8InCpp String physicalCameraId);
  android.hardware.camera.common.CameraResourceCost getResourceCost();
  boolean isStreamCombinationSupported(
      in android.hardware.camera.device.StreamConfiguration streams);
  android.hardware.camera.device.ICameraDeviceSession open(
      in android.hardware.camera.device.ICameraDeviceCallback callback);
  android.hardware.camera.device.ICameraInjectionSession openInjectionSession(
      in android.hardware.camera.device.ICameraDeviceCallback callback);
  void setTorchMode(in boolean on);
  void turnOnTorchWithStrengthLevel(in int torchStrength);
  int getTorchStrengthLevel();
}

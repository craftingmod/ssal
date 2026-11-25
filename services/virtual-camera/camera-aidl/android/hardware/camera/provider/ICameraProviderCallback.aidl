package android.hardware.camera.provider;
@VintfStability
interface ICameraProviderCallback {
  void cameraDeviceStatusChange(
      in @utf8InCpp String cameraDeviceName,
      in android.hardware.camera.common.CameraDeviceStatus newStatus);
  void torchModeStatusChange(
      in @utf8InCpp String cameraDeviceName,
      in android.hardware.camera.common.TorchModeStatus newStatus);
  void physicalCameraDeviceStatusChange(
      in @utf8InCpp String cameraDeviceName,
      in @utf8InCpp String physicalCameraDeviceName,
      in android.hardware.camera.common.CameraDeviceStatus newStatus);
}

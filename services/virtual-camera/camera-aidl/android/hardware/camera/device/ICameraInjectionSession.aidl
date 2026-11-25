package android.hardware.camera.device;
@VintfStability
interface ICameraInjectionSession {
  void configureInjectionStreams(
      in android.hardware.camera.device.StreamConfiguration requestedConfiguration,
      in android.hardware.camera.device.CameraMetadata characteristics);
  void stopInjection();
}

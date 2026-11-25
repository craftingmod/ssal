package android.hardware.camera.device;
@VintfStability
union NotifyMsg {
  android.hardware.camera.device.ErrorMsg error;
  android.hardware.camera.device.ShutterMsg shutter;
}

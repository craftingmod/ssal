package android.hardware.camera.device;
@VintfStability
interface ICameraOfflineSession {
  void close();
  android.hardware.common.fmq.MQDescriptor<byte, android.hardware.common.fmq.SynchronizedReadWrite>
      getCaptureResultMetadataQueue();
  void setCallback(in android.hardware.camera.device.ICameraDeviceCallback cb);
}

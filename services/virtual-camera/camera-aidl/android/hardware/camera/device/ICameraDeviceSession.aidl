package android.hardware.camera.device;
@VintfStability
interface ICameraDeviceSession {
  void close();
  android.hardware.camera.device.HalStream[] configureStreams(
      in android.hardware.camera.device.StreamConfiguration requestedConfiguration);
  android.hardware.camera.device.CameraMetadata constructDefaultRequestSettings(
      in android.hardware.camera.device.RequestTemplate type);
  void flush();
  android.hardware.common.fmq.MQDescriptor<byte, android.hardware.common.fmq.SynchronizedReadWrite>
      getCaptureRequestMetadataQueue();
  android.hardware.common.fmq.MQDescriptor<byte, android.hardware.common.fmq.SynchronizedReadWrite>
      getCaptureResultMetadataQueue();
  boolean isReconfigurationRequired(
      in android.hardware.camera.device.CameraMetadata oldSessionParams,
      in android.hardware.camera.device.CameraMetadata newSessionParams);
  int processCaptureRequest(
      in android.hardware.camera.device.CaptureRequest[] requests,
      in android.hardware.camera.device.BufferCache[] cachesToRemove);
  void signalStreamFlush(in int[] streamIds, in int streamConfigCounter);
  android.hardware.camera.device.ICameraOfflineSession switchToOffline(
      in android.hardware.camera.device.ICameraDeviceCallback cb,
      in int[] streamsToKeep,
      out android.hardware.camera.device.CameraOfflineSessionInfo offlineSessionInfo);
  void repeatingRequestEnd(in int frameNumber, in int[] streamIds);
}

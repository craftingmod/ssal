#include <android/hardware_buffer_jni.h>

JNIEXPORT jboolean JNICALL Java_dev_ssal_app_AppAgent_sendHardwareFrame(
        JNIEnv *env, jclass type, jint fd, jobject hardware_buffer) {
    (void)type;
    AHardwareBuffer *buffer = AHardwareBuffer_fromHardwareBuffer(env, hardware_buffer);
    return fd >= 0 && buffer && AHardwareBuffer_sendHandleToUnixSocket(buffer, fd) == 0;
}

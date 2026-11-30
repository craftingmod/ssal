#include <aaudio/AAudio.h>
#include <android/log.h>
#include <jni.h>

#include <array>
#include <cstdint>

namespace {
constexpr int32_t kSampleRate = 48000;
constexpr int32_t kMaxFrames = 8192;
constexpr int64_t kReadTimeoutNs = 350000000;
}

extern "C" JNIEXPORT jlong JNICALL
Java_alyac_android_ssalsurface_MicrophoneHostBridge_openCapture(
        JNIEnv* env, jobject, jstring packageName) {
    AAudioStreamBuilder* builder = nullptr;
    if (AAudio_createStreamBuilder(&builder) != AAUDIO_OK) return 0;
    const char* name = env->GetStringUTFChars(packageName, nullptr);
    if (!name) {
        AAudioStreamBuilder_delete(builder);
        return 0;
    }
    AAudioStreamBuilder_setPackageName(builder, name);
    env->ReleaseStringUTFChars(packageName, name);
    AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_INPUT);
    AAudioStreamBuilder_setSharingMode(builder, AAUDIO_SHARING_MODE_SHARED);
    AAudioStreamBuilder_setInputPreset(builder, AAUDIO_INPUT_PRESET_GENERIC);
    AAudioStreamBuilder_setSampleRate(builder, kSampleRate);
    AAudioStreamBuilder_setChannelCount(builder, 1);
    AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_I16);
    AAudioStream* stream = nullptr;
    const auto result = AAudioStreamBuilder_openStream(builder, &stream);
    AAudioStreamBuilder_delete(builder);
    if (result != AAUDIO_OK) {
        __android_log_print(ANDROID_LOG_WARN, "SsalMicrophone", "AAudio open: %s",
                            AAudio_convertResultToText(result));
        return 0;
    }
    if (AAudioStream_getSampleRate(stream) != kSampleRate ||
        AAudioStream_getChannelCount(stream) != 1 ||
        AAudioStream_getFormat(stream) != AAUDIO_FORMAT_PCM_I16 ||
        AAudioStream_requestStart(stream) != AAUDIO_OK) {
        AAudioStream_close(stream);
        return 0;
    }
    return reinterpret_cast<jlong>(stream);
}

extern "C" JNIEXPORT jboolean JNICALL
Java_alyac_android_ssalsurface_MicrophoneHostBridge_readCapture(
        JNIEnv* env, jobject, jlong handle, jbyteArray pcm, jint bytes) {
    if (bytes <= 0 || bytes > kMaxFrames * 2 || bytes % 2 ||
        bytes > env->GetArrayLength(pcm)) return JNI_FALSE;
    auto* stream = reinterpret_cast<AAudioStream*>(handle);
    std::array<int16_t, kMaxFrames> data;
    const auto count = AAudioStream_read(stream, data.data(), bytes / 2, kReadTimeoutNs);
    if (count != bytes / 2) return JNI_FALSE;
    env->SetByteArrayRegion(pcm, 0, bytes, reinterpret_cast<const jbyte*>(data.data()));
    return env->ExceptionCheck() ? JNI_FALSE : JNI_TRUE;
}

extern "C" JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_MicrophoneHostBridge_closeCapture(JNIEnv*, jobject, jlong handle) {
    auto* stream = reinterpret_cast<AAudioStream*>(handle);
    AAudioStream_requestStop(stream);
    AAudioStream_close(stream);
}

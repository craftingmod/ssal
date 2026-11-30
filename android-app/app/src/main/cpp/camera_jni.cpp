#include <jni.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>

#include <cstdint>
#include <cstring>

#ifndef __NR_memfd_create
#if defined(__aarch64__)
#define __NR_memfd_create 279
#endif
#endif

#ifndef MFD_CLOEXEC
#define MFD_CLOEXEC 0x0001U
#endif

extern "C" JNIEXPORT jint JNICALL
Java_alyac_android_ssalsurface_CameraHostBridge_nativeCreateRingMemfd(
        JNIEnv*, jobject, jint sizeBytes) {
    if (sizeBytes <= 0) return -1;
    int fd = static_cast<int>(syscall(__NR_memfd_create, "ssal-camera-ring", MFD_CLOEXEC));
    if (fd < 0) return -1;
    if (ftruncate(fd, static_cast<off_t>(sizeBytes)) != 0) {
        close(fd);
        return -1;
    }
    return fd;
}

extern "C" JNIEXPORT jlong JNICALL
Java_alyac_android_ssalsurface_CameraHostBridge_nativeMapRing(
        JNIEnv*, jobject, jint fd, jint sizeBytes) {
    if (fd < 0 || sizeBytes <= 0) return 0;
    void* ptr = mmap(nullptr, static_cast<size_t>(sizeBytes),
                     PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (ptr == MAP_FAILED) return 0;
    return reinterpret_cast<jlong>(ptr);
}

extern "C" JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_CameraHostBridge_nativeUnmapRing(
        JNIEnv*, jobject, jlong addr, jint sizeBytes) {
    if (addr != 0 && sizeBytes > 0) {
        munmap(reinterpret_cast<void*>(addr), static_cast<size_t>(sizeBytes));
    }
}

extern "C" JNIEXPORT jboolean JNICALL
Java_alyac_android_ssalsurface_CameraHostBridge_nativeWriteI420Slot(
        JNIEnv* env, jobject,
        jlong addr, jint slotOffset,
        jobject yBuf, jint yRowStride,
        jobject uBuf, jint uRowStride, jint uPixelStride,
        jobject vBuf, jint vRowStride, jint vPixelStride,
        jint width, jint height) {
    if (addr == 0 || slotOffset < 0 || width <= 0 || height <= 0) return JNI_FALSE;
    auto* ySrc = static_cast<const uint8_t*>(env->GetDirectBufferAddress(yBuf));
    auto* uSrc = static_cast<const uint8_t*>(env->GetDirectBufferAddress(uBuf));
    auto* vSrc = static_cast<const uint8_t*>(env->GetDirectBufferAddress(vBuf));
    if (!ySrc || !uSrc || !vSrc) return JNI_FALSE;

    const jlong yCap = env->GetDirectBufferCapacity(yBuf);
    const jlong uCap = env->GetDirectBufferCapacity(uBuf);
    const jlong vCap = env->GetDirectBufferCapacity(vBuf);
    if (yCap < static_cast<jlong>(height - 1) * yRowStride + width) return JNI_FALSE;
    const int cw = width / 2;
    const int ch = height / 2;
    if (uCap < static_cast<jlong>(ch - 1) * uRowStride + static_cast<jlong>(cw - 1) * uPixelStride + 1) {
        return JNI_FALSE;
    }
    if (vCap < static_cast<jlong>(ch - 1) * vRowStride + static_cast<jlong>(cw - 1) * vPixelStride + 1) {
        return JNI_FALSE;
    }

    auto* dst = reinterpret_cast<uint8_t*>(addr) + slotOffset;
    uint8_t* dstY = dst;
    for (int r = 0; r < height; ++r) {
        std::memcpy(dstY + r * width, ySrc + r * yRowStride, static_cast<size_t>(width));
    }

    uint8_t* dstU = dstY + width * height;
    uint8_t* dstV = dstU + cw * ch;
    for (int r = 0; r < ch; ++r) {
        const uint8_t* uRow = uSrc + r * uRowStride;
        const uint8_t* vRow = vSrc + r * vRowStride;
        uint8_t* du = dstU + r * cw;
        uint8_t* dv = dstV + r * cw;
        if (uPixelStride == 1 && vPixelStride == 1) {
            std::memcpy(du, uRow, static_cast<size_t>(cw));
            std::memcpy(dv, vRow, static_cast<size_t>(cw));
        } else {
            for (int c = 0; c < cw; ++c) {
                du[c] = uRow[c * uPixelStride];
                dv[c] = vRow[c * vPixelStride];
            }
        }
    }
    return JNI_TRUE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_alyac_android_ssalsurface_CameraHostBridge_nativeWriteBytesSlot(
        JNIEnv* env, jobject,
        jlong addr, jint slotOffset, jint maxBytes,
        jobject srcBuf, jint byteLen) {
    if (addr == 0 || slotOffset < 0 || maxBytes <= 0 || byteLen <= 0 || byteLen > maxBytes) {
        return JNI_FALSE;
    }
    auto* src = static_cast<const uint8_t*>(env->GetDirectBufferAddress(srcBuf));
    if (!src) return JNI_FALSE;
    const jlong cap = env->GetDirectBufferCapacity(srcBuf);
    if (cap < static_cast<jlong>(byteLen)) return JNI_FALSE;
    std::memcpy(reinterpret_cast<uint8_t*>(addr) + slotOffset, src, static_cast<size_t>(byteLen));
    return JNI_TRUE;
}

#pragma once

#include <stdint.h>

namespace ssal::media {

constexpr uint32_t kProtocolMagic = 0x53534D44;  // "SSMD"
constexpr uint32_t kProtocolVersion = 1;

// Android MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible
constexpr int32_t kColorFormatYUV420Flexible = 0x7F420888;

enum class CodecType : uint32_t {
    Avc = 1,
    Hevc = 2,
    Vp9 = 3,
    Av1 = 4,
};

enum class MsgType : uint32_t {
    Init = 1,
    DecodeInput = 2,
    Flush = 3,
    Close = 4,
};

enum class ReplyType : uint32_t {
    InitOk = 1,
    FrameOutput = 2,
    FlushOk = 3,
    Error = 4,
};

enum InputFlags : uint32_t {
    kInputFlagCsd = 1u << 0,
    kInputFlagEos = 1u << 1,
    kInputFlagKeyFrame = 1u << 2,
};

enum OutputFlags : uint32_t {
    kOutputFlagEos = 1u << 0,
    kOutputFlagFormatChanged = 1u << 1,
};

struct InitRequest {
    uint32_t magic;
    uint32_t version;
    CodecType codec;
    uint32_t width;
    uint32_t height;
    uint32_t inputBufSize;
    uint32_t outputSlotCount;
    uint32_t outputSlotSize;
};

struct InitResponse {
    ReplyType type;
    int32_t status;
    uint32_t width;
    uint32_t height;
    int32_t stride;
    int32_t sliceHeight;
    int32_t colorFormat;
};

struct ClientMsg {
    MsgType type;
    uint32_t flags;
    uint64_t seq;
    uint64_t ptsUs;
    uint32_t offset;
    uint32_t size;
};

struct ServerReply {
    ReplyType type;
    int32_t status;
    uint32_t flags;
    uint32_t slotIndex;
    uint64_t seq;
    uint64_t ptsUs;
    uint32_t dataSize;
    uint32_t width;
    uint32_t height;
    int32_t stride;
    int32_t sliceHeight;
    int32_t colorFormat;
    int32_t cropLeft;
    int32_t cropTop;
    int32_t cropRight;
    int32_t cropBottom;
};

inline const char* codecToMime(CodecType codec) {
    switch (codec) {
        case CodecType::Avc:
            return "video/avc";
        case CodecType::Hevc:
            return "video/hevc";
        case CodecType::Vp9:
            return "video/x-vnd.on2.vp9";
        case CodecType::Av1:
            return "video/av01";
    }
    return nullptr;
}

}  // namespace ssal::media

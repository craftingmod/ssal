// Host NDK AMediaCodec bridge (Step 1 verification binary) for ssal.
#include "protocol.h"

#include <errno.h>
#include <fcntl.h>
#include <media/NdkMediaCodec.h>
#include <media/NdkMediaFormat.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <unistd.h>

#include <algorithm>
#include <thread>
#include <vector>

using namespace ssal::media;

namespace {

int createMemfd(const char* name, size_t size) {
    int fd = static_cast<int>(syscall(__NR_memfd_create, name, MFD_CLOEXEC));
    if (fd < 0) return -1;
    if (ftruncate(fd, static_cast<off_t>(size)) != 0) {
        close(fd);
        return -1;
    }
    return fd;
}

bool readExact(int fd, void* buf, size_t len) {
    uint8_t* p = static_cast<uint8_t*>(buf);
    size_t done = 0;
    while (done < len) {
        ssize_t n = read(fd, p + done, len - done);
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (n == 0) return false;
        done += static_cast<size_t>(n);
    }
    return true;
}

bool writeAll(int fd, const void* buf, size_t len) {
    const uint8_t* p = static_cast<const uint8_t*>(buf);
    size_t done = 0;
    while (done < len) {
        ssize_t n = write(fd, p + done, len - done);
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (n == 0) return false;
        done += static_cast<size_t>(n);
    }
    return true;
}

bool sendWithFds(int sock, const void* buf, size_t len, const int* fds, size_t fdCount) {
    struct iovec iov {};
    iov.iov_base = const_cast<void*>(buf);
    iov.iov_len = len;

    char cmsgBuf[CMSG_SPACE(sizeof(int) * 4)]{};
    struct msghdr msg {};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    if (fdCount > 0) {
        msg.msg_control = cmsgBuf;
        msg.msg_controllen = CMSG_SPACE(sizeof(int) * fdCount);
        struct cmsghdr* cmsg = CMSG_FIRSTHDR(&msg);
        cmsg->cmsg_level = SOL_SOCKET;
        cmsg->cmsg_type = SCM_RIGHTS;
        cmsg->cmsg_len = CMSG_LEN(sizeof(int) * fdCount);
        memcpy(CMSG_DATA(cmsg), fds, sizeof(int) * fdCount);
    }
    while (true) {
        ssize_t n = sendmsg(sock, &msg, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        return static_cast<size_t>(n) == len;
    }
}

bool recvWithFds(int sock, void* buf, size_t len, int* fds, size_t expectedFds) {
    struct iovec iov {};
    iov.iov_base = buf;
    iov.iov_len = len;

    char cmsgBuf[CMSG_SPACE(sizeof(int) * 4)]{};
    struct msghdr msg {};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsgBuf;
    msg.msg_controllen = sizeof(cmsgBuf);

    ssize_t n = -1;
    do {
        n = recvmsg(sock, &msg, MSG_WAITALL);
    } while (n < 0 && errno == EINTR);

    if (n <= 0 || static_cast<size_t>(n) != len) return false;

    size_t gotFds = 0;
    for (struct cmsghdr* cmsg = CMSG_FIRSTHDR(&msg); cmsg != nullptr;
         cmsg = CMSG_NXTHDR(&msg, cmsg)) {
        if (cmsg->cmsg_level == SOL_SOCKET && cmsg->cmsg_type == SCM_RIGHTS) {
            size_t count = (cmsg->cmsg_len - CMSG_LEN(0)) / sizeof(int);
            for (size_t i = 0; i < count; ++i) {
                int fd = -1;
                memcpy(&fd, CMSG_DATA(cmsg) + i * sizeof(int), sizeof(int));
                if (gotFds < expectedFds) {
                    fds[gotFds++] = fd;
                } else {
                    close(fd);
                }
            }
        }
    }
    if (gotFds != expectedFds) {
        for (size_t i = 0; i < gotFds; ++i) close(fds[i]);
        return false;
    }
    return true;
}

bool verifyMemfdSize(int fd, size_t requiredSize) {
    struct stat st {};
    if (fstat(fd, &st) != 0 || st.st_size < 0) return false;
    return static_cast<uint64_t>(st.st_size) >= requiredSize;
}

struct OutputFormatState {
    uint32_t width = 0;
    uint32_t height = 0;
    int32_t stride = 0;
    int32_t sliceHeight = 0;
    int32_t colorFormat = 0;
    int32_t cropLeft = 0;
    int32_t cropTop = 0;
    int32_t cropRight = 0;
    int32_t cropBottom = 0;
};

void updateOutputFormat(AMediaCodec* codec, OutputFormatState& state) {
    AMediaFormat* fmt = AMediaCodec_getOutputFormat(codec);
    if (!fmt) return;
    int32_t v = 0;
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_WIDTH, &v) && v > 0) {
        state.width = static_cast<uint32_t>(v);
    }
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_HEIGHT, &v) && v > 0) {
        state.height = static_cast<uint32_t>(v);
    }
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_STRIDE, &v)) state.stride = v;
    if (AMediaFormat_getInt32(fmt, "slice-height", &v)) state.sliceHeight = v;
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_COLOR_FORMAT, &v)) state.colorFormat = v;
    AMediaFormat_getInt32(fmt, "crop-left", &state.cropLeft);
    AMediaFormat_getInt32(fmt, "crop-top", &state.cropTop);
    AMediaFormat_getInt32(fmt, "crop-right", &state.cropRight);
    AMediaFormat_getInt32(fmt, "crop-bottom", &state.cropBottom);
    AMediaFormat_delete(fmt);
}

bool sendErrorReply(int client, int32_t status, uint64_t seq = 0) {
    ServerReply reply{};
    reply.type = ReplyType::Error;
    reply.status = status;
    reply.seq = seq;
    return writeAll(client, &reply, sizeof(reply));
}

bool drainOutputs(int client, AMediaCodec* codec, uint8_t* outMap, uint32_t slotCount,
                  uint32_t slotSize, uint32_t& nextSlot, uint64_t seq,
                  OutputFormatState& fmtState, bool waitForEos) {
    int64_t timeoutUs = waitForEos ? 20000 : 5000;
    for (int iter = 0; iter < (waitForEos ? 100 : 16); ++iter) {
        AMediaCodecBufferInfo info{};
        ssize_t outIdx = AMediaCodec_dequeueOutputBuffer(codec, &info, timeoutUs);
        timeoutUs = waitForEos ? 20000 : 0;

        if (outIdx == AMEDIACODEC_INFO_TRY_AGAIN_LATER) {
            if (!waitForEos) break;
            continue;
        }
        if (outIdx == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED) {
            updateOutputFormat(codec, fmtState);
            continue;
        }
        if (outIdx == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED) {
            continue;
        }
        if (outIdx < 0) {
            sendErrorReply(client, static_cast<int32_t>(outIdx), seq);
            return false;
        }

        uint32_t slotIdx = nextSlot;
        nextSlot = (nextSlot + 1) % slotCount;
        uint32_t copyBytes = 0;

        if (info.size > 0) {
            size_t bufSize = 0;
            uint8_t* outBuf = AMediaCodec_getOutputBuffer(codec, static_cast<size_t>(outIdx), &bufSize);
            if (outBuf && static_cast<size_t>(info.offset) + static_cast<size_t>(info.size) <= bufSize) {
                copyBytes = std::min(static_cast<uint32_t>(info.size), slotSize);
                memcpy(outMap + static_cast<size_t>(slotIdx) * slotSize,
                       outBuf + info.offset, copyBytes);
            }
        }

        AMediaCodec_releaseOutputBuffer(codec, static_cast<size_t>(outIdx), false);

        ServerReply reply{};
        reply.type = ReplyType::FrameOutput;
        reply.status = 0;
        reply.flags = (info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM) ? kOutputFlagEos : 0;
        reply.slotIndex = slotIdx;
        reply.seq = seq;
        reply.ptsUs = static_cast<uint64_t>(info.presentationTimeUs);
        reply.dataSize = copyBytes;
        reply.width = fmtState.width;
        reply.height = fmtState.height;
        reply.stride = fmtState.stride;
        reply.sliceHeight = fmtState.sliceHeight;
        reply.colorFormat = fmtState.colorFormat;
        reply.cropLeft = fmtState.cropLeft;
        reply.cropTop = fmtState.cropTop;
        reply.cropRight = fmtState.cropRight;
        reply.cropBottom = fmtState.cropBottom;

        if (!writeAll(client, &reply, sizeof(reply))) return false;
        if (reply.flags & kOutputFlagEos) break;
    }
    return true;
}

void serveClient(int client) {
    InitRequest req{};
    int fds[2] = {-1, -1};
    if (!recvWithFds(client, &req, sizeof(req), fds, 2)) {
        close(client);
        return;
    }
    int inFd = fds[0];
    int outFd = fds[1];

    auto cleanupFds = [&]() {
        if (inFd >= 0) close(inFd);
        if (outFd >= 0) close(outFd);
    };

    const char* mime = codecToMime(req.codec);
    uint64_t outTotalSize = static_cast<uint64_t>(req.outputSlotCount) * req.outputSlotSize;
    if (req.magic != kProtocolMagic || req.version != kProtocolVersion || !mime ||
        req.width == 0 || req.height == 0 || req.inputBufSize == 0 ||
        req.outputSlotCount == 0 || req.outputSlotSize == 0 ||
        outTotalSize > (256ULL * 1024 * 1024) ||
        !verifyMemfdSize(inFd, req.inputBufSize) ||
        !verifyMemfdSize(outFd, static_cast<size_t>(outTotalSize))) {
        InitResponse resp{};
        resp.type = ReplyType::Error;
        resp.status = -EINVAL;
        writeAll(client, &resp, sizeof(resp));
        cleanupFds();
        close(client);
        return;
    }

    uint8_t* inMap = static_cast<uint8_t*>(
        mmap(nullptr, req.inputBufSize, PROT_READ, MAP_SHARED, inFd, 0));
    uint8_t* outMap = static_cast<uint8_t*>(
        mmap(nullptr, static_cast<size_t>(outTotalSize), PROT_READ | PROT_WRITE, MAP_SHARED, outFd, 0));
    if (inMap == MAP_FAILED || outMap == MAP_FAILED) {
        if (inMap != MAP_FAILED) munmap(inMap, req.inputBufSize);
        if (outMap != MAP_FAILED) munmap(outMap, static_cast<size_t>(outTotalSize));
        InitResponse resp{};
        resp.type = ReplyType::Error;
        resp.status = -ENOMEM;
        writeAll(client, &resp, sizeof(resp));
        cleanupFds();
        close(client);
        return;
    }

    AMediaCodec* codec = AMediaCodec_createDecoderByType(mime);
    if (!codec) {
        fprintf(stderr, "ssal-media-host: createDecoderByType(%s) failed\n", mime);
        InitResponse resp{};
        resp.type = ReplyType::Error;
        resp.status = -ENOENT;
        writeAll(client, &resp, sizeof(resp));
        munmap(inMap, req.inputBufSize);
        munmap(outMap, static_cast<size_t>(outTotalSize));
        cleanupFds();
        close(client);
        return;
    }

    AMediaFormat* fmt = AMediaFormat_new();
    AMediaFormat_setString(fmt, AMEDIAFORMAT_KEY_MIME, mime);
    AMediaFormat_setInt32(fmt, AMEDIAFORMAT_KEY_WIDTH, static_cast<int32_t>(req.width));
    AMediaFormat_setInt32(fmt, AMEDIAFORMAT_KEY_HEIGHT, static_cast<int32_t>(req.height));

    media_status_t mrc = AMediaCodec_configure(codec, fmt, nullptr, nullptr, 0);
    AMediaFormat_delete(fmt);
    if (mrc != AMEDIA_OK) {
        fprintf(stderr, "ssal-media-host: AMediaCodec_configure(%s) failed: %d\n", mime, mrc);
        InitResponse resp{};
        resp.type = ReplyType::Error;
        resp.status = static_cast<int32_t>(mrc);
        writeAll(client, &resp, sizeof(resp));
        AMediaCodec_delete(codec);
        munmap(inMap, req.inputBufSize);
        munmap(outMap, static_cast<size_t>(outTotalSize));
        cleanupFds();
        close(client);
        return;
    }

    mrc = AMediaCodec_start(codec);
    if (mrc != AMEDIA_OK) {
        fprintf(stderr, "ssal-media-host: AMediaCodec_start(%s) failed: %d\n", mime, mrc);
        InitResponse resp{};
        resp.type = ReplyType::Error;
        resp.status = static_cast<int32_t>(mrc);
        writeAll(client, &resp, sizeof(resp));
        AMediaCodec_delete(codec);
        munmap(inMap, req.inputBufSize);
        munmap(outMap, static_cast<size_t>(outTotalSize));
        cleanupFds();
        close(client);
        return;
    }

    OutputFormatState fmtState{};
    fmtState.width = req.width;
    fmtState.height = req.height;
    updateOutputFormat(codec, fmtState);

    InitResponse okResp{};
    okResp.type = ReplyType::InitOk;
    okResp.status = 0;
    okResp.width = fmtState.width;
    okResp.height = fmtState.height;
    okResp.stride = fmtState.stride;
    okResp.sliceHeight = fmtState.sliceHeight;
    okResp.colorFormat = fmtState.colorFormat;
    if (!writeAll(client, &okResp, sizeof(okResp))) {
        AMediaCodec_stop(codec);
        AMediaCodec_delete(codec);
        munmap(inMap, req.inputBufSize);
        munmap(outMap, static_cast<size_t>(outTotalSize));
        cleanupFds();
        close(client);
        return;
    }

    uint32_t nextSlot = 0;
    ClientMsg msg{};
    while (readExact(client, &msg, sizeof(msg))) {
        if (msg.type == MsgType::Close) break;

        if (msg.type == MsgType::Flush) {
            AMediaCodec_flush(codec);
            ServerReply reply{};
            reply.type = ReplyType::FlushOk;
            reply.seq = msg.seq;
            if (!writeAll(client, &reply, sizeof(reply))) break;
            continue;
        }

        if (msg.type != MsgType::DecodeInput) {
            sendErrorReply(client, -EINVAL, msg.seq);
            break;
        }

        if (static_cast<uint64_t>(msg.offset) + msg.size > req.inputBufSize) {
            sendErrorReply(client, -EINVAL, msg.seq);
            break;
        }

        ssize_t inIdx = AMediaCodec_dequeueInputBuffer(codec, 50000);
        if (inIdx < 0) {
            sendErrorReply(client, -EAGAIN, msg.seq);
            continue;
        }

        size_t inCap = 0;
        uint8_t* inBuf = AMediaCodec_getInputBuffer(codec, static_cast<size_t>(inIdx), &inCap);
        if (!inBuf || msg.size > inCap) {
            sendErrorReply(client, -EMSGSIZE, msg.seq);
            break;
        }
        if (msg.size > 0) {
            memcpy(inBuf, inMap + msg.offset, msg.size);
        }

        uint32_t codecFlags = 0;
        if (msg.flags & kInputFlagCsd) codecFlags |= AMEDIACODEC_BUFFER_FLAG_CODEC_CONFIG;
        if (msg.flags & kInputFlagEos) codecFlags |= AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM;

        mrc = AMediaCodec_queueInputBuffer(codec, static_cast<size_t>(inIdx), 0, msg.size,
                                           msg.ptsUs, codecFlags);
        if (mrc != AMEDIA_OK) {
            sendErrorReply(client, static_cast<int32_t>(mrc), msg.seq);
            break;
        }

        if (!drainOutputs(client, codec, outMap, req.outputSlotCount, req.outputSlotSize,
                          nextSlot, msg.seq, fmtState, (msg.flags & kInputFlagEos) != 0)) {
            break;
        }
    }

    AMediaCodec_stop(codec);
    AMediaCodec_delete(codec);
    munmap(inMap, req.inputBufSize);
    munmap(outMap, static_cast<size_t>(outTotalSize));
    cleanupFds();
    close(client);
}

int runServer(const char* sockPath, bool dropUid, int maxClients = 0) {
    unlink(sockPath);
    int srv = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (srv < 0) {
        fprintf(stderr, "ssal-media-host: socket failed: %s\n", strerror(errno));
        return 1;
    }

    struct sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    if (strlen(sockPath) >= sizeof(addr.sun_path)) {
        fprintf(stderr, "ssal-media-host: socket path too long\n");
        close(srv);
        return 1;
    }
    strncpy(addr.sun_path, sockPath, sizeof(addr.sun_path) - 1);

    if (bind(srv, reinterpret_cast<struct sockaddr*>(&addr), sizeof(addr)) != 0 ||
        chmod(sockPath, 0666) != 0 ||
        listen(srv, 16) != 0) {
        fprintf(stderr, "ssal-media-host: bind/listen %s failed: %s\n", sockPath, strerror(errno));
        close(srv);
        return 1;
    }

    if (dropUid) {
        if (setresgid(1000, 1000, 1000) != 0 || setresuid(1000, 1000, 1000) != 0) {
            fprintf(stderr, "ssal-media-host: drop uid to 1000 failed: %s\n", strerror(errno));
        }
    }

    printf("host_media_bridge_ready=%s\n", sockPath);
    fflush(stdout);

    int handled = 0;
    for (;;) {
        int client = accept4(srv, nullptr, nullptr, SOCK_CLOEXEC);
        if (client < 0) {
            if (errno == EINTR) continue;
            break;
        }
        ++handled;
        if (maxClients > 0 && handled >= maxClients) {
            serveClient(client);
            break;
        }
        std::thread(serveClient, client).detach();
    }

    close(srv);
    unlink(sockPath);
    return 0;
}

// Build a spec-compliant 64x64 H.264 Baseline Annex-B SPS+PPS+IDR(I_PCM) stream.
void buildTestH264Stream(std::vector<uint8_t>& sps, std::vector<uint8_t>& pps,
                         std::vector<uint8_t>& idr) {
    // 64x64: pic_width_in_mbs_minus1 = 3 (ue(3)=00100), pic_height_in_map_units_minus1 = 3 (00100)
    // SPS bits after 67 42 C0 0A:
    // 1(sps) 1(fn) 1(poc) 1(poc_lsb) 1(ref) 0(gaps) 00 100(w=3) 00100(h=3) 1(mbs) 0 0 0 1(stop) 00000
    // = 11111000 10000100 10001000 = F8 84 88
    sps = {0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x0A, 0xF8, 0x84, 0x88};
    pps = {0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x38, 0x80};

    // IDR slice header + 16 I_PCM macroblocks (4x4 MBs = 64x64):
    // First MB: header + I_PCM (ue(25)=000011010) + 2 align zero bits -> 65 88 84 08 68
    idr = {0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x08, 0x68};
    // MB 0 samples: Y=0x60, U=0x80, V=0x80 (384 bytes)
    idr.insert(idr.end(), 256, 0x60);
    idr.insert(idr.end(), 128, 0x80);
    // Remaining 15 MBs: I_PCM (000011010) -> byte-aligned 0x0D 0x00 (9 bits + 7 zero align bits!)
    for (int mb = 1; mb < 16; ++mb) {
        idr.push_back(0x0D);
        idr.push_back(0x00);
        idr.insert(idr.end(), 256, 0x60);
        idr.insert(idr.end(), 128, 0x80);
    }
    idr.push_back(0x80);  // rbsp_trailing_bits
}

int connectUnix(const char* sockPath) {
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    struct sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    if (strlen(sockPath) >= sizeof(addr.sun_path)) {
        close(fd);
        return -1;
    }
    strncpy(addr.sun_path, sockPath, sizeof(addr.sun_path) - 1);
    if (connect(fd, reinterpret_cast<struct sockaddr*>(&addr), sizeof(addr)) != 0) {
        close(fd);
        return -1;
    }
    return fd;
}

int runSelfTest(const char* sockPath) {
    unlink(sockPath);
    std::thread srvThread([sockPath]() { runServer(sockPath, false, 1); });
    struct JoinGuard {
        std::thread& t;
        ~JoinGuard() {
            if (t.joinable()) t.join();
        }
    } joinGuard{srvThread};
    srvThread.detach();

    int sock = -1;
    for (int i = 0; i < 50; ++i) {
        sock = connectUnix(sockPath);
        if (sock >= 0) break;
        usleep(20000);
    }
    if (sock < 0) {
        fprintf(stderr, "selftest: failed to connect to %s\n", sockPath);
        return 1;
    }

    constexpr uint32_t kW = 64, kH = 64, kInSize = 256 * 1024, kSlots = 4, kSlotSize = 64 * 1024;
    int inFd = createMemfd("ssal_media_in", kInSize);
    int outFd = createMemfd("ssal_media_out", kSlots * kSlotSize);
    if (inFd < 0 || outFd < 0) {
        fprintf(stderr, "selftest: memfd_create failed: %s\n", strerror(errno));
        return 1;
    }

    auto* inMap = static_cast<uint8_t*>(mmap(nullptr, kInSize, PROT_READ | PROT_WRITE, MAP_SHARED, inFd, 0));
    auto* outMap = static_cast<uint8_t*>(mmap(nullptr, kSlots * kSlotSize, PROT_READ, MAP_SHARED, outFd, 0));

    InitRequest req{};
    req.magic = kProtocolMagic;
    req.version = kProtocolVersion;
    req.codec = CodecType::Avc;
    req.width = kW;
    req.height = kH;
    req.inputBufSize = kInSize;
    req.outputSlotCount = kSlots;
    req.outputSlotSize = kSlotSize;

    int fds[2] = {inFd, outFd};
    if (!sendWithFds(sock, &req, sizeof(req), fds, 2)) {
        fprintf(stderr, "selftest: sendWithFds failed\n");
        return 1;
    }

    InitResponse initResp{};
    if (!readExact(sock, &initResp, sizeof(initResp)) || initResp.type != ReplyType::InitOk) {
        fprintf(stderr, "selftest: init failed status=%d\n", initResp.status);
        return 1;
    }
    printf("selftest: InitOk width=%u height=%u stride=%d color=0x%x\n",
           initResp.width, initResp.height, initResp.stride, initResp.colorFormat);

    std::vector<uint8_t> sps, pps, idr;
    buildTestH264Stream(sps, pps, idr);

    auto sendChunk = [&](const std::vector<uint8_t>& data, uint64_t seq, uint64_t pts, uint32_t flags) {
        if (!data.empty()) memcpy(inMap, data.data(), data.size());
        ClientMsg m{};
        m.type = MsgType::DecodeInput;
        m.flags = flags;
        m.seq = seq;
        m.ptsUs = pts;
        m.offset = 0;
        m.size = static_cast<uint32_t>(data.size());
        return writeAll(sock, &m, sizeof(m));
    };

    std::vector<uint8_t> csd = sps;
    csd.insert(csd.end(), pps.begin(), pps.end());

    if (!sendChunk(csd, 1, 0, kInputFlagCsd) ||
        !sendChunk(idr, 2, 33333, kInputFlagKeyFrame) ||
        !sendChunk({}, 3, 66666, kInputFlagEos)) {
        fprintf(stderr, "selftest: sendChunk failed\n");
        return 1;
    }

    bool gotFrame = false;
    ServerReply reply{};
    while (readExact(sock, &reply, sizeof(reply))) {
        if (reply.type == ReplyType::Error) {
            fprintf(stderr, "selftest: server error=%d seq=%llu\n",
                    reply.status, static_cast<unsigned long long>(reply.seq));
            return 1;
        }
        if (reply.type == ReplyType::FrameOutput) {
            if (reply.dataSize > 0) {
                const uint8_t* frame = outMap + static_cast<size_t>(reply.slotIndex) * kSlotSize;
                printf("selftest: decoded frame slot=%u bytes=%u %ux%u stride=%d sliceH=%d fmt=0x%x y0=0x%02x\n",
                       reply.slotIndex, reply.dataSize, reply.width, reply.height,
                       reply.stride, reply.sliceHeight, reply.colorFormat, frame[0]);
                gotFrame = true;
            }
            if (reply.flags & kOutputFlagEos) break;
        }
    }

    ClientMsg closeMsg{};
    closeMsg.type = MsgType::Close;
    writeAll(sock, &closeMsg, sizeof(closeMsg));
    munmap(inMap, kInSize);
    munmap(outMap, kSlots * kSlotSize);
    close(inFd);
    close(outFd);
    close(sock);
    if (srvThread.joinable()) srvThread.join();
    unlink(sockPath);

    if (!gotFrame) {
        fprintf(stderr, "selftest: no decoded frame received\n");
        return 1;
    }
    printf("selftest: PASS\n");
    return 0;
}

}  // namespace

int main(int argc, char** argv) {
    signal(SIGPIPE, SIG_IGN);
    if (argc >= 3 && strcmp(argv[1], "serve") == 0) {
        bool dropUid = !(argc >= 4 && strcmp(argv[3], "--no-drop-uid") == 0);
        return runServer(argv[2], dropUid);
    }
    if (argc >= 2 && strcmp(argv[1], "selftest") == 0) {
        const char* sockPath = argc >= 3 ? argv[2] : "/data/local/tmp/ssal-media-selftest.sock";
        return runSelfTest(sockPath);
    }
    fprintf(stderr,
            "usage:\n"
            "  ssal-media-host serve <unix-socket-path> [--no-drop-uid]\n"
            "  ssal-media-host selftest [unix-socket-path]\n");
    return 2;
}

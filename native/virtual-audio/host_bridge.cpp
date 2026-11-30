// Host AAudio bridge for Guest ssal-virtual-audio.
#include "pcm_queue.h"

#include <aaudio/AAudio.h>
#include <errno.h>
#include <inttypes.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <chrono>
#include <thread>
#include <vector>

static bool readExact(int fd, void* buf, size_t len) {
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

struct AudioHeader {
    uint32_t sampleRateHz;
    uint32_t channelCount;
    uint32_t bytesPerSample;
};

using namespace std::chrono_literals;

static aaudio_data_callback_result_t renderAudio(
    AAudioStream*, void* context, void* output, int32_t frames) {
    static_cast<ssal::audio::PcmQueue*>(context)->render(output, frames);
    return AAUDIO_CALLBACK_RESULT_CONTINUE;
}

static bool waitForState(AAudioStream* stream, aaudio_stream_state_t transient,
                         aaudio_stream_state_t expected) {
    aaudio_stream_state_t state = AAUDIO_STREAM_STATE_UNKNOWN;
    aaudio_result_t result = AAudioStream_waitForStateChange(stream, transient, &state, 100000000LL);
    if (result == AAUDIO_OK && state == expected) return true;
    fprintf(stderr, "ssal-audio-host: expected AAudio state %d, got %d (%s)\n",
            expected, state, AAudio_convertResultToText(result));
    return false;
}

static void reportPlayback(AAudioStream* stream, const ssal::audio::PcmQueue& pcm) {
    fprintf(stderr, "ssal-audio-host: callback stats xrun=%d silent_frames=%" PRIu64 "\n",
            AAudioStream_getXRunCount(stream), pcm.silentFrames());
}

static void serveClient(int client) {
    AudioHeader hdr{};
    if (!readExact(client, &hdr, sizeof(hdr)) || hdr.sampleRateHz < 8000 ||
        hdr.sampleRateHz > 192000 || (hdr.channelCount != 1 && hdr.channelCount != 2) ||
        (hdr.bytesPerSample != 2 && hdr.bytesPerSample != 4)) {
        close(client);
        return;
    }

    ssal::audio::PcmQueue pcm;
    AAudioStreamBuilder* builder = nullptr;
    AAudioStream* stream = nullptr;
    if (AAudio_createStreamBuilder(&builder) != AAUDIO_OK || !builder) {
        fprintf(stderr, "ssal-audio-host: AAudio_createStreamBuilder failed\n");
        close(client);
        return;
    }
    AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_OUTPUT);
    AAudioStreamBuilder_setSharingMode(builder, AAUDIO_SHARING_MODE_SHARED);
    AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
    AAudioStreamBuilder_setSampleRate(builder, static_cast<int32_t>(hdr.sampleRateHz));
    AAudioStreamBuilder_setChannelCount(builder, static_cast<int32_t>(hdr.channelCount));
    AAudioStreamBuilder_setFormat(
        builder, hdr.bytesPerSample == 4 ? AAUDIO_FORMAT_PCM_FLOAT : AAUDIO_FORMAT_PCM_I16);
    AAudioStreamBuilder_setDataCallback(builder, renderAudio, &pcm);

    aaudio_result_t rc = AAudioStreamBuilder_openStream(builder, &stream);
    AAudioStreamBuilder_delete(builder);
    if (rc != AAUDIO_OK || !stream) {
        fprintf(stderr, "ssal-audio-host: AAudioStreamBuilder_openStream failed: %s\n",
                AAudio_convertResultToText(rc));
        close(client);
        return;
    }
    if (AAudioStream_getSampleRate(stream) != static_cast<int32_t>(hdr.sampleRateHz) ||
        AAudioStream_getChannelCount(stream) != static_cast<int32_t>(hdr.channelCount) ||
        AAudioStream_getFormat(stream) != (hdr.bytesPerSample == 4 ? AAUDIO_FORMAT_PCM_FLOAT : AAUDIO_FORMAT_PCM_I16)) {
        fprintf(stderr,
                "ssal-audio-host: negotiated PCM configuration mismatch "
                "(req rate=%u ch=%u bps=%u, got rate=%d ch=%d fmt=%d)\n",
                hdr.sampleRateHz, hdr.channelCount, hdr.bytesPerSample,
                AAudioStream_getSampleRate(stream), AAudioStream_getChannelCount(stream),
                AAudioStream_getFormat(stream));
        AAudioStream_close(stream);
        close(client);
        return;
    }

    int32_t burst = AAudioStream_getFramesPerBurst(stream);
    if (burst <= 0 || burst > INT32_MAX / 2) {
        fprintf(stderr, "ssal-audio-host: invalid AAudio burst %d\n", burst);
        AAudioStream_close(stream);
        close(client);
        return;
    }
    uint32_t frameBytes = hdr.channelCount * hdr.bytesPerSample;
    int32_t queueFrames = 2 * burst;
    pcm.configure(queueFrames, frameBytes);
    AAudioStream_setBufferSizeInFrames(stream, 2 * burst);

    fprintf(stderr, "ssal-audio-host: opened AAudio callback rate=%u ch=%u bps=%u "
                    "burst=%d buf=%d queue=%d sharing=%d performance=%d\n",
            hdr.sampleRateHz, hdr.channelCount, hdr.bytesPerSample,
            burst, AAudioStream_getBufferSizeInFrames(stream), queueFrames,
            AAudioStream_getSharingMode(stream), AAudioStream_getPerformanceMode(stream));

    bool started = false;
    auto startupDeadline = std::chrono::steady_clock::time_point::min();
    std::vector<uint8_t> buf;
    uint32_t len = 0;
    while (true) {
        if (!readExact(client, &len, sizeof(len))) {
            // Let the callback consume PCM already received before the socket closed.
            auto deadline = std::max(std::chrono::steady_clock::now() + 100ms, startupDeadline);
            while (started && pcm.queuedFrames() && std::chrono::steady_clock::now() < deadline) {
                std::this_thread::sleep_for(1ms);
            }
            break;
        }
        if (len == 0) {
            if (started) {
                if (AAudioStream_requestPause(stream) != AAUDIO_OK ||
                    !waitForState(stream, AAUDIO_STREAM_STATE_PAUSING, AAUDIO_STREAM_STATE_PAUSED) ||
                    AAudioStream_requestFlush(stream) != AAUDIO_OK ||
                    !waitForState(stream, AAUDIO_STREAM_STATE_FLUSHING, AAUDIO_STREAM_STATE_FLUSHED)) break;
                pcm.discard();
                reportPlayback(stream, pcm);
                started = false;
            }
            continue;
        }
        if (len > 1024 * 1024 || len % frameBytes) break;
        buf.resize(len);
        if (!readExact(client, buf.data(), len)) break;
        size_t frames = len / frameBytes;
        size_t written = pcm.push(buf.data(), frames);
        if (!started) {
            if (AAudioStream_requestStart(stream) != AAUDIO_OK) break;
            started = true;
            // A legacy FAST track can wait for a priority boost before its first callback.
            startupDeadline = std::chrono::steady_clock::now() + 1s;
        }
        auto deadline = std::max(std::chrono::steady_clock::now() + 100ms, startupDeadline);
        while (written < frames) {
            size_t added = pcm.push(buf.data() + written * frameBytes, frames - written);
            if (added) {
                written += added;
                startupDeadline = std::chrono::steady_clock::time_point::min();
                deadline = std::chrono::steady_clock::now() + 100ms;
                continue;
            }
            if (AAudioStream_getState(stream) == AAUDIO_STREAM_STATE_DISCONNECTED ||
                std::chrono::steady_clock::now() >= deadline) break;
            // Apply backpressure on the socket reader without waking it from the callback.
            std::this_thread::sleep_for(1ms);
        }
        if (written != frames) {
            fprintf(stderr, "ssal-audio-host: PCM callback stalled (AAudio state=%d)\n",
                    AAudioStream_getState(stream));
            break;
        }
    }

    AAudioStream_requestStop(stream);
    reportPlayback(stream, pcm);
    AAudioStream_close(stream);
    close(client);
}

int main(int argc, char** argv) {
    signal(SIGPIPE, SIG_IGN);
    if (argc != 3 || strcmp(argv[1], "serve") != 0) {
        fprintf(stderr, "usage: ssal-audio-host serve <unix-socket-path>\n");
        return 2;
    }
    const char* sockPath = argv[2];
    unlink(sockPath);

    int srv = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (srv < 0) {
        fprintf(stderr, "ssal-audio-host: socket failed: %s\n", strerror(errno));
        return 1;
    }

    struct sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    if (strlen(sockPath) >= sizeof(addr.sun_path)) {
        fprintf(stderr, "ssal-audio-host: socket path too long\n");
        close(srv);
        return 1;
    }
    strncpy(addr.sun_path, sockPath, sizeof(addr.sun_path) - 1);
    if (bind(srv, reinterpret_cast<struct sockaddr*>(&addr), sizeof(addr)) != 0 ||
        chmod(sockPath, 0666) != 0 ||
        listen(srv, 16) != 0) {
        fprintf(stderr, "ssal-audio-host: bind/listen %s failed: %s\n", sockPath, strerror(errno));
        close(srv);
        return 1;
    }
    if (setresgid(1000, 1000, 1000) != 0 || setresuid(1000, 1000, 1000) != 0) {
        fprintf(stderr, "ssal-audio-host: drop uid to 1000 failed: %s\n", strerror(errno));
    }

    printf("host_audio_bridge_ready=%s\n", sockPath);
    fflush(stdout);

    for (;;) {
        int client = accept4(srv, nullptr, nullptr, SOCK_CLOEXEC);
        if (client < 0) {
            if (errno == EINTR) continue;
            break;
        }
        std::thread(serveClient, client).detach();
    }

    close(srv);
    unlink(sockPath);
    return 0;
}

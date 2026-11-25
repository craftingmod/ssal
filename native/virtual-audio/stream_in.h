// Included after the shared HIDL stream helpers in main.cpp.
static constexpr uint32_t kMicFrames = 960;
static constexpr size_t kMaxMicBytes = 16384;
static std::atomic<bool> micMuted{false};

static bool trustedMicCaller(const Parcel& parcel) {
    // Locally constructed test parcels have no kernel sender.
    return parcel.senderUid() == 1041 || parcel.senderUid() == UINT32_MAX;
}

enum MicResult : int32_t {
    kMicOk = 0,
    kMicInvalidArguments = 2,
    kMicInvalidState = 3,
    kMicNotSupported = 4,
};

struct MicReadCommand {
    int32_t op;
    uint32_t padding;
    uint64_t bytes;
};
struct MicReadStatus {
    int32_t result = 0;
    int32_t op = 0;
    uint64_t value = 0;
    uint64_t time = 0;
};
static_assert(sizeof(MicReadCommand) == 16 && sizeof(MicReadStatus) == 24);

class VirtualStreamIn : public BHwBinder {
public:
    explicit VirtualStreamIn(const StreamParams& params) : params_(params) {}

    status_t onTransact(uint32_t code, const Parcel& data, Parcel* reply, uint32_t,
                        TransactCallback cb) override {
        static const char* const chain[] = {
            "android.hardware.audio@7.0::IStreamIn",
            "android.hardware.audio@7.0::IStream",
            "android.hidl.base@1.0::IBase",
        };
        if (code >= IBinder::FIRST_HIDL_TRANSACTION) return handleIBase(code, data, reply, chain, 3, cb);
        if (!trustedMicCaller(data)) return -EACCES;
        if (!data.enforceInterface(chain[code <= 19 ? 1 : 0])) return ssal::BAD_TYPE;
        std::lock_guard<std::mutex> lock(mutex_);
        writeToParcel(Status::ok(), reply);
        status_t rc = OK;
        switch (code) {
            case 1: rc = reply->writeUint64(params_.frameSize()); break;
            case 2: rc = reply->writeUint64(params_.frameCount); break;
            case 3: rc = reply->writeUint64(params_.frameSize() * params_.frameCount); break;
            case 5: reply->writeInt32(0); return writeAudioConfigBase(reply, params_, cb);
            case 9: // standby
                if (reader_) reader_->disconnect();
                rc = reply->writeInt32(0);
                break;
            case 4:  // getSupportedProfiles (fixed in policy XML)
            case 10: // getDevices
            case 13: // getParameters
            case 26: // getActiveMicrophones
                reply->writeInt32(kMicNotSupported); rc = writeEmptyVec(reply); break;
            case 19: // close
                reader_.reset();
                rc = reply->writeInt32(closed_ ? kMicInvalidState : kMicOk);
                closed_ = true;
                break;
            case 22: // updateSinkMetadata
                rc = reply->writeInt32(0); break;
            case 23: { // prepareForReading
                uint32_t frameSize = 0, frames = 0;
                if (data.readUint32(&frameSize) != OK || data.readUint32(&frames) != OK)
                    return ssal::BAD_VALUE;
                const uint64_t bytes = static_cast<uint64_t>(frameSize) * frames;
                MicResult result = kMicOk;
                if (closed_ || reader_) result = kMicInvalidState;
                else if ((frameSize != 1 && frameSize != params_.frameSize()) ||
                         !bytes || bytes > kMaxMicBytes || bytes % params_.frameSize())
                    result = kMicInvalidArguments;
                else {
                    reader_ = std::make_unique<Reader>(bytes);
                    if (!reader_->start()) { reader_.reset(); result = kMicInvalidState; }
                }
                rc = reply->writeInt32(result);
                if (result == 0) {
                    if (rc == OK) rc = reader_->commands.describe(reply);
                    if (rc == OK) rc = reader_->audio.describe(reply);
                    if (rc == OK) rc = reader_->status.describe(reply);
                } else {
                    for (int i = 0; i < 3 && rc == OK; ++i) rc = ssal::audio::Queue::emptyDescriptor(reply);
                }
                if (rc == OK) rc = reply->writeInt32(result == 0 ? reader_->tid.load() : 0);
                break;
            }
            case 24: rc = reply->writeUint32(0); break; // getInputFramesLost
            case 25: { // getCapturePosition
                const auto pos = reader_ ? reader_->position() : MicReadStatus{kMicInvalidState};
                reply->writeInt32(pos.result);
                reply->writeUint64(pos.value);
                rc = reply->writeUint64(pos.time);
                break;
            }
            case 20: { // getAudioSource
                static constexpr char source[] = "AUDIO_SOURCE_MIC";
                hidl_string value;
                value.setToExternal(source, sizeof(source) - 1);
                size_t handle = 0;
                reply->writeInt32(0);
                rc = reply->writeBuffer(&value, sizeof(value), &handle);
                if (rc == OK) rc = writeEmbeddedToParcel(value, reply, handle, 0);
                if (rc == OK && cb) cb(*reply);
                return rc;
            }
            case 17: case 18: // MMAP is not supported
                return ssal::UNKNOWN_TRANSACTION;
            default:
                rc = reply->writeInt32(kMicNotSupported); break;
        }
        if (rc == OK && cb) cb(*reply);
        return rc;
    }

private:
    struct Reader {
        ssal::audio::Queue commands{sizeof(MicReadCommand), sizeof(MicReadCommand)};
        ssal::audio::Queue audio;
        ssal::audio::Queue status{sizeof(MicReadStatus), sizeof(MicReadStatus)};
        std::atomic<int32_t> tid{0};
        std::atomic<bool> stopping{false};
        pthread_t thread{};
        bool running = false;
        std::mutex ioMutex;
        int fd = -1;
        uint64_t frames = 0;
        uint64_t time = 0;
        std::vector<uint8_t> pcm;

        explicit Reader(size_t bytes) : audio(bytes, 1, true), pcm(bytes) {}
        bool start() {
            if (!commands.valid() || !audio.valid() || !status.valid()) return false;
            if (pthread_create(&thread, nullptr, [](void* raw) -> void* {
                static_cast<Reader*>(raw)->run();
                return nullptr;
            }, this) != 0) return false;
            running = true;
            while (!tid.load()) sched_yield();
            return true;
        }
        ~Reader() {
            stopping.store(true);
            if (running) {
                audio.wake(2);
                pthread_join(thread, nullptr);
            }
            disconnect();
        }
        void disconnect() {
            std::lock_guard<std::mutex> lock(ioMutex);
            closeSocket();
        }
        void closeSocket() {
            if (fd >= 0) close(fd);
            fd = -1;
        }
        void connectSocket() {
            fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
            if (fd < 0) return;
            const timeval timeout{0, 750000};
            sockaddr_un address{};
            address.sun_family = AF_UNIX;
            strcpy(address.sun_path, "/run/ssal/mic.sock");
            if (setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) < 0 ||
                setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) < 0 ||
                connect(fd, reinterpret_cast<sockaddr*>(&address), sizeof(address)) < 0) closeSocket();
        }
        bool readSocket(uint32_t bytes) {
            if (fd < 0) connectSocket();
            if (fd < 0 || !writeExact(fd, &bytes, sizeof(bytes))) return false;
            size_t offset = 0;
            while (offset < bytes) {
                const ssize_t n = recv(fd, pcm.data() + offset, bytes - offset, 0);
                if (n < 0 && errno == EINTR) continue;
                if (n <= 0) return false;
                offset += static_cast<size_t>(n);
            }
            return true;
        }
        MicReadStatus position() {
            std::lock_guard<std::mutex> lock(ioMutex);
            return {time ? kMicOk : kMicInvalidState, 1, frames, time};
        }
        static uint64_t now() {
            timespec ts{};
            clock_gettime(CLOCK_MONOTONIC, &ts);
            return static_cast<uint64_t>(ts.tv_sec) * 1000000000 + ts.tv_nsec;
        }
        void readPcm(uint32_t bytes) {
            std::lock_guard<std::mutex> lock(ioMutex);
            const uint64_t start = now();
            if (micMuted.load() || !readSocket(bytes) || micMuted.load()) {
                closeSocket();
                memset(pcm.data(), 0, bytes);
                const uint64_t deadline = start + uint64_t{bytes} * 1000000000 / 96000;
                const timespec wake{static_cast<time_t>(deadline / 1000000000),
                                    static_cast<long>(deadline % 1000000000)};
                while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &wake, nullptr) == EINTR) {}
            }
            frames += bytes / sizeof(int16_t);
            time = now();
        }
        void run() {
            tid.store(gettid());
            while (!stopping.load()) {
                MicReadCommand cmd{};
                if (!commands.read(&cmd, sizeof(cmd))) { audio.wait(2); continue; }
                MicReadStatus response{kMicInvalidArguments, cmd.op};
                if (cmd.op == 0 && cmd.bytes <= pcm.size() && cmd.bytes % sizeof(int16_t) == 0) {
                    if (cmd.bytes) readPcm(static_cast<uint32_t>(cmd.bytes));
                    if (audio.write(pcm.data(), cmd.bytes)) response = {kMicOk, 0, cmd.bytes, 0};
                    else response.result = kMicInvalidState;
                } else if (cmd.op == 1) {
                    response = position();
                }
                if (!status.write(&response, sizeof(response))) break;
                audio.wake(1); // NOT_EMPTY
            }
        }
    };
    StreamParams params_;
    std::unique_ptr<Reader> reader_;
    std::mutex mutex_;
    bool closed_ = false;
};

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <GLES2/gl2ext.h>
#include <android/hardware_buffer.h>
#include <android/log.h>
#include <android/native_window_jni.h>
#include <dlfcn.h>
#include <errno.h>
#include <jni.h>
#include <linux/sync_file.h>
#include <poll.h>
#include <sys/eventfd.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <future>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <unordered_map>
#include <utility>
#include <vector>

#define LOG_TAG "SsalNativePresenter"
#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, LOG_TAG, __VA_ARGS__)
#define LOGW(...) __android_log_print(ANDROID_LOG_WARN, LOG_TAG, __VA_ARGS__)
#define LOGE(...) __android_log_print(ANDROID_LOG_ERROR, LOG_TAG, __VA_ARGS__)

namespace {

constexpr uint32_t kPacketMagic = 0x5353414C; // 'SSAL'
constexpr uint32_t kPacketVersion = 1;
constexpr uint32_t kReleaseVersion = 2;
constexpr uint32_t kReleaseMagic = 0x534c5253; // SRLS
constexpr uint32_t kTouchMagic = 0x53544348; // 'STCH'
constexpr uint32_t kDisplayMagic = 0x53444953; // SDIS
constexpr uint32_t kVsyncMagic = 0x59535653; // SVSY
constexpr uint32_t kKeyMagic = 0x534B4559; // 'SKEY'
constexpr uint32_t kTouchVersion = 1;
constexpr uint32_t kMaxTouchPointers = 10;
constexpr size_t kMaxScmFds = 32;
constexpr size_t kMaxInts = 256;
constexpr int32_t kCreateFromHandleMethodRegister = 1;
constexpr int32_t kCreateFromHandleMethodClone = 2;
constexpr char kFrameLatencyTag[] = "SsalFrameLatency";

long long monotonic_ns() {
    timespec now{};
    clock_gettime(CLOCK_MONOTONIC, &now);
    return now.tv_sec * 1'000'000'000LL + now.tv_nsec;
}

struct TouchPointer {
    int32_t id;
    float x;
    float y;
    float pressure;
};

struct TouchPacketHeader {
    uint32_t magic;
    uint32_t version;
    int32_t action;
    uint32_t pointer_count;
    int64_t down_time_ms;
    int64_t event_time_ms;
};

static_assert(sizeof(TouchPointer) == 16, "TouchPointer size mismatch");
static_assert(sizeof(TouchPacketHeader) == 32, "TouchPacketHeader size mismatch");

struct PresenterPacketHeader {
    uint32_t magic;
    uint32_t version;
    int32_t slot;
    uint32_t width;
    uint32_t height;
    uint32_t format;
    int32_t dataspace;
    uint32_t num_fds;
    uint32_t num_ints;
    uint32_t has_fence;
};

struct native_handle_t {
    int version;
    int numFds;
    int numInts;
    int data[0];
};

using CreateFromHandleFn = int (*)(const AHardwareBuffer_Desc* desc,
                                   const native_handle_t* handle,
                                   int32_t method,
                                   AHardwareBuffer** outBuffer);

CreateFromHandleFn load_create_from_handle() {
    void* lib = dlopen("libnativewindow.so", RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        LOGE("dlopen(libnativewindow.so) failed: %s", dlerror());
        return nullptr;
    }
    auto fn = reinterpret_cast<CreateFromHandleFn>(
        dlsym(lib, "AHardwareBuffer_createFromHandle"));
    if (!fn) {
        LOGE("dlsym(AHardwareBuffer_createFromHandle) failed: %s", dlerror());
    }
    return fn;
}

int connect_unix_seqpacket(const std::string& addr) {
    int fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) {
        return -1;
    }

    struct sockaddr_un sun {};
    sun.sun_family = AF_UNIX;
    socklen_t addr_len = 0;

    if (!addr.empty() && addr[0] == '@') {
        const size_t name_len = addr.size() - 1;
        if (name_len + 1 > sizeof(sun.sun_path)) {
            close(fd);
            errno = ENAMETOOLONG;
            return -1;
        }
        sun.sun_path[0] = '\0';
        std::memcpy(sun.sun_path + 1, addr.data() + 1, name_len);
        addr_len = static_cast<socklen_t>(sizeof(sun.sun_family) + 1 + name_len);
    } else {
        if (addr.size() + 1 > sizeof(sun.sun_path)) {
            close(fd);
            errno = ENAMETOOLONG;
            return -1;
        }
        std::memcpy(sun.sun_path, addr.c_str(), addr.size() + 1);
        addr_len = static_cast<socklen_t>(sizeof(sun.sun_family) + addr.size() + 1);
    }

    if (connect(fd, reinterpret_cast<struct sockaddr*>(&sun), addr_len) < 0) {
        int saved = errno;
        close(fd);
        errno = saved;
        return -1;
    }
    return fd;
}

int bind_unix_seqpacket(const std::string& path) {
    if (path.empty() || path.size() + 1 > sizeof(sockaddr_un::sun_path)) {
        errno = ENAMETOOLONG;
        return -1;
    }
    int fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) {
        return -1;
    }
    unlink(path.c_str());

    struct sockaddr_un sun {};
    sun.sun_family = AF_UNIX;
    std::memcpy(sun.sun_path, path.c_str(), path.size() + 1);
    const auto addr_len = static_cast<socklen_t>(sizeof(sun.sun_family) + path.size() + 1);

    if (bind(fd, reinterpret_cast<struct sockaddr*>(&sun), addr_len) < 0 ||
        listen(fd, 4) < 0) {
        int saved = errno;
        close(fd);
        unlink(path.c_str());
        errno = saved;
        return -1;
    }
    chmod(path.c_str(), 0600);
    return fd;
}

void close_fds(const std::vector<int>& fds) {
    for (int fd : fds) {
        if (fd >= 0) {
            close(fd);
        }
    }
}

struct NativePresenter {
    using Buffer = std::shared_ptr<AHardwareBuffer>;

    struct Release {
        uint32_t magic = kReleaseMagic;
        int32_t slot;
        uint64_t seq;
    };
    static_assert(sizeof(Release) == 16);

    struct Completion {
        Release packet;
        int fence;
        Completion(int32_t slot, uint64_t seq, int fence)
            : packet{kReleaseMagic, slot, seq}, fence(fence) {}
        ~Completion() { if (fence >= 0) close(fence); }
    };

    struct Frame {
        PresenterPacketHeader header;
        Buffer buffer;
        int fence;
        NativePresenter& owner;
        uint64_t epoch;
        uint64_t seq;
        long long received_ns = 0;
        std::unique_ptr<std::promise<bool>> local_completion;
        bool local_drawn = false;

        Frame(PresenterPacketHeader header, Buffer buffer, int fence, NativePresenter& owner,
              uint64_t epoch, uint64_t seq)
            : header(header), buffer(std::move(buffer)), fence(fence),
              owner(owner), epoch(epoch), seq(seq) {}
        ~Frame() {
            if (fence >= 0) close(fence);
            if (seq) owner.queue_release(epoch, header.slot, seq, -1);
            if (local_completion) local_completion->set_value(local_drawn);
        }
    };

    struct CachedSlot {
        Buffer buffer;
        EGLImageKHR image = EGL_NO_IMAGE_KHR;
        GLuint texture = 0;
    };

    struct DisplayInfo {
        uint32_t magic = kDisplayMagic;
        uint32_t version = kPacketVersion;
        uint32_t width;
        uint32_t height;
        uint32_t refresh_mhz;
    };
    static_assert(sizeof(DisplayInfo) == 20);

    struct VsyncAnchor {
        uint32_t magic;
        uint32_t refresh_mhz;
        int64_t expected_present_ns;
    };
    static_assert(sizeof(VsyncAnchor) == 16);

    struct DisplayTiming {
        DisplayInfo mode;
        VsyncAnchor anchor;
    };

    struct Input {
        TouchPacketHeader header;
        TouchPointer pointers[kMaxTouchPointers];

        bool is_move() const {
            return header.magic == kTouchMagic && (header.action & 0xff) == 2;
        }
    };
    static_assert(sizeof(Input) ==
                  sizeof(TouchPacketHeader) + kMaxTouchPointers * sizeof(TouchPointer));

    std::string socket_addr;
    const bool trace_frames = __android_log_is_loggable(ANDROID_LOG_DEBUG, kFrameLatencyTag,
                                                        ANDROID_LOG_INFO);
    CreateFromHandleFn create_from_handle = nullptr;
    std::atomic<bool> running{true};
    const int wake_fd = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
    std::mutex input_mutex;
    std::deque<Input> input_queue;
    bool peer_connected = false;
    uint64_t peer_epoch = 0;
    std::deque<std::unique_ptr<Completion>> release_queue;
    std::atomic<bool> supports_release{false};
    std::atomic<bool> render_stopping{false};
    std::condition_variable close_cv;
    bool fenced_peer = false;
    bool release_drained = false;
    std::optional<DisplayTiming> display_info;
    uint64_t display_revision = 0;
    std::atomic<bool> replay_requested{false};

    std::mutex render_mutex;
    std::condition_variable render_cv;
    std::unique_ptr<Frame> mailbox;
    uint64_t connection_generation = 0;
    bool has_current_frame = false;
    uint64_t frame_request = 0;
    ANativeWindow* requested_window = nullptr;
    int32_t requested_width = 0;
    int32_t requested_height = 0;
    uint64_t surface_request = 0;
    uint64_t surface_applied = 0;
    std::thread render_thread;

    ANativeWindow* window = nullptr;
    int32_t surface_width = 0;
    int32_t surface_height = 0;

    EGLDisplay egl_display = EGL_NO_DISPLAY;
    EGLConfig egl_config = nullptr;
    EGLContext egl_context = EGL_NO_CONTEXT;
    EGLSurface egl_surface = EGL_NO_SURFACE;
    struct PresentSample {
        unsigned long long epoch;
        unsigned long long seq;
        EGLuint64KHR frame_id;
        long long swap_end_ns;
    };
    std::deque<PresentSample> present_samples;
    PFNEGLGETNEXTFRAMEIDANDROIDPROC next_frame_id = nullptr;
    PFNEGLGETFRAMETIMESTAMPSANDROIDPROC frame_timestamps = nullptr;
    GLuint gl_program = 0;
    GLint gl_tex_loc = -1;
    PFNEGLGETNATIVECLIENTBUFFERANDROIDPROC pfn_eglGetNativeClientBufferANDROID = nullptr;
    PFNEGLCREATEIMAGEKHRPROC pfn_eglCreateImageKHR = nullptr;
    PFNEGLDESTROYIMAGEKHRPROC pfn_eglDestroyImageKHR = nullptr;
    PFNGLEGLIMAGETARGETTEXTURE2DOESPROC pfn_glEGLImageTargetTexture2DOES = nullptr;
    PFNEGLCREATESYNCKHRPROC create_sync = nullptr;
    PFNEGLWAITSYNCKHRPROC wait_sync = nullptr;
    PFNEGLDESTROYSYNCKHRPROC destroy_sync = nullptr;
    PFNEGLDUPNATIVEFENCEFDANDROIDPROC dup_native_fence = nullptr;

    std::mutex geom_mutex;
    uint32_t guest_width = 0;
    uint32_t guest_height = 0;
    int32_t dst_x = 0;
    int32_t dst_y = 0;
    int32_t dst_w = 0;
    int32_t dst_h = 0;

    uint32_t probed_width = 0;
    uint32_t probed_height = 0;
    uint32_t probed_format = 0;
    uint32_t probed_stride = 0;

    std::unordered_map<int32_t, Buffer> slot_cache;
    std::unordered_map<int32_t, CachedSlot> textures;
    std::thread rx_thread;

    explicit NativePresenter(std::string addr)
        : socket_addr(std::move(addr)) {
        render_thread = std::thread(&NativePresenter::render_loop, this);
        if (!socket_addr.empty()) rx_thread = std::thread(&NativePresenter::run_loop, this);
    }


    ~NativePresenter() {
        std::unique_ptr<Frame> dropped;
        {
            std::lock_guard<std::mutex> lock(render_mutex);
            render_stopping.store(true, std::memory_order_release);
            dropped = std::move(mailbox);
        }
        dropped.reset();
        render_cv.notify_all();
        render_thread.join();
        {
            std::unique_lock<std::mutex> lock(input_mutex);
            wake_receiver();
            close_cv.wait_for(lock, std::chrono::milliseconds(500), [&] {
                return !peer_connected || !fenced_peer || release_drained;
            });
        }
        running.store(false, std::memory_order_release);
        wake_receiver();
        if (rx_thread.joinable()) rx_thread.join();
        if (requested_window) ANativeWindow_release(requested_window);
        if (wake_fd >= 0) close(wake_fd);
    }

    void wake_receiver() const {
        if (wake_fd >= 0) {
            uint64_t signal = 1;
            while (write(wake_fd, &signal, sizeof(signal)) < 0 && errno == EINTR) {}
        }
    }

    void clear_slot_cache() {
        slot_cache.clear();
        std::unique_ptr<Frame> dropped;
        {
            std::lock_guard<std::mutex> lock(render_mutex);
            dropped = std::move(mailbox);
            ++connection_generation;
            has_current_frame = false;
        }
        render_cv.notify_one();
    }

    static GLuint compile_shader(GLenum type, const char* src) {
        GLuint shader = glCreateShader(type);
        if (!shader) {
            return 0;
        }
        glShaderSource(shader, 1, &src, nullptr);
        glCompileShader(shader);
        GLint ok = 0;
        glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
        if (!ok) {
            char log[256]{};
            glGetShaderInfoLog(shader, sizeof(log), nullptr, log);
            LOGE("Shader compile failed: %s", log);
            glDeleteShader(shader);
            return 0;
        }
        return shader;
    }

    bool ensure_egl() {
        if (egl_context != EGL_NO_CONTEXT) {
            return true;
        }
        egl_display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
        if (egl_display == EGL_NO_DISPLAY || !eglInitialize(egl_display, nullptr, nullptr)) {
            LOGE("eglInitialize failed: 0x%x", eglGetError());
            egl_display = EGL_NO_DISPLAY;
            return false;
        }
        const EGLint cfg_attrs[] = {
            EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT_KHR,
            EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
            EGL_RED_SIZE, 8,
            EGL_GREEN_SIZE, 8,
            EGL_BLUE_SIZE, 8,
            EGL_ALPHA_SIZE, 8,
            EGL_NONE,
        };
        EGLint num_cfg = 0;
        if (!eglChooseConfig(egl_display, cfg_attrs, &egl_config, 1, &num_cfg) || num_cfg < 1) {
            LOGE("eglChooseConfig failed: 0x%x", eglGetError());
            return false;
        }
        const EGLint ctx_attrs[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
        egl_context = eglCreateContext(egl_display, egl_config, EGL_NO_CONTEXT, ctx_attrs);
        if (egl_context == EGL_NO_CONTEXT) {
            LOGE("eglCreateContext failed: 0x%x", eglGetError());
            return false;
        }
        pfn_eglGetNativeClientBufferANDROID =
            reinterpret_cast<PFNEGLGETNATIVECLIENTBUFFERANDROIDPROC>(
                eglGetProcAddress("eglGetNativeClientBufferANDROID"));
        pfn_eglCreateImageKHR =
            reinterpret_cast<PFNEGLCREATEIMAGEKHRPROC>(
                eglGetProcAddress("eglCreateImageKHR"));
        pfn_eglDestroyImageKHR =
            reinterpret_cast<PFNEGLDESTROYIMAGEKHRPROC>(
                eglGetProcAddress("eglDestroyImageKHR"));
        pfn_glEGLImageTargetTexture2DOES =
            reinterpret_cast<PFNGLEGLIMAGETARGETTEXTURE2DOESPROC>(
                eglGetProcAddress("glEGLImageTargetTexture2DOES"));
        create_sync = nullptr;
        wait_sync = nullptr;
        destroy_sync = nullptr;
        dup_native_fence = nullptr;
        const char* extensions = eglQueryString(egl_display, EGL_EXTENSIONS);
        if (extensions && strstr(extensions, "EGL_ANDROID_native_fence_sync")) {
            create_sync = reinterpret_cast<PFNEGLCREATESYNCKHRPROC>(
                eglGetProcAddress("eglCreateSyncKHR"));
            destroy_sync = reinterpret_cast<PFNEGLDESTROYSYNCKHRPROC>(
                eglGetProcAddress("eglDestroySyncKHR"));
            dup_native_fence = reinterpret_cast<PFNEGLDUPNATIVEFENCEFDANDROIDPROC>(
                eglGetProcAddress("eglDupNativeFenceFDANDROID"));
            if (strstr(extensions, "EGL_KHR_wait_sync")) {
                wait_sync = reinterpret_cast<PFNEGLWAITSYNCKHRPROC>(
                    eglGetProcAddress("eglWaitSyncKHR"));
            }
        }
        if (!pfn_eglGetNativeClientBufferANDROID || !pfn_eglCreateImageKHR ||
            !pfn_eglDestroyImageKHR || !pfn_glEGLImageTargetTexture2DOES) {
            LOGE("Missing required EGL/GLES OES extension functions");
            return false;
        }
        return true;
    }

    bool ensure_gl_resources() {
        if (gl_program != 0) {
            return true;
        }

        static const char kVertSrc[] = R"(#version 300 es
            out vec2 vUv;
            void main() {
                vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1);
                vUv = vec2(corner.x, 1.0 - corner.y);
                gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
            }
        )";
        static const char kFragSrc[] = R"(#version 300 es
            #extension GL_OES_EGL_image_external_essl3 : require
            precision mediump float;
            in vec2 vUv;
            uniform samplerExternalOES uTex;
            out vec4 color;
            void main() {
                color = texture(uTex, vUv);
            }
        )";
        GLuint vs = compile_shader(GL_VERTEX_SHADER, kVertSrc);
        GLuint fs = compile_shader(GL_FRAGMENT_SHADER, kFragSrc);
        if (!vs || !fs) {
            if (vs) glDeleteShader(vs);
            if (fs) glDeleteShader(fs);
            return false;
        }
        gl_program = glCreateProgram();
        glAttachShader(gl_program, vs);
        glAttachShader(gl_program, fs);
        glLinkProgram(gl_program);
        glDeleteShader(vs);
        glDeleteShader(fs);
        GLint linked = 0;
        glGetProgramiv(gl_program, GL_LINK_STATUS, &linked);
        if (!linked) {
            LOGE("GL program link failed");
            glDeleteProgram(gl_program);
            gl_program = 0;
            return false;
        }
        gl_tex_loc = glGetUniformLocation(gl_program, "uTex");
        return true;
    }

    void destroy_slot(CachedSlot& slot) {
        glDeleteTextures(1, &slot.texture);
        pfn_eglDestroyImageKHR(egl_display, slot.image);
    }

    void clear_textures() {
        for (auto& entry : textures) destroy_slot(entry.second);
        textures.clear();
    }

    void destroy_egl_surface() {
        present_samples.clear();
        next_frame_id = nullptr;
        frame_timestamps = nullptr;
        if (egl_display != EGL_NO_DISPLAY && egl_surface != EGL_NO_SURFACE) {
            clear_textures();
            eglMakeCurrent(egl_display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
            eglDestroySurface(egl_display, egl_surface);
            egl_surface = EGL_NO_SURFACE;
        }
    }

    void enable_present_timestamps() {
        const auto supported = reinterpret_cast<PFNEGLGETFRAMETIMESTAMPSUPPORTEDANDROIDPROC>(
            eglGetProcAddress("eglGetFrameTimestampSupportedANDROID"));
        const auto get_id = reinterpret_cast<PFNEGLGETNEXTFRAMEIDANDROIDPROC>(
            eglGetProcAddress("eglGetNextFrameIdANDROID"));
        const auto get_times = reinterpret_cast<PFNEGLGETFRAMETIMESTAMPSANDROIDPROC>(
            eglGetProcAddress("eglGetFrameTimestampsANDROID"));
        if (supported && get_id && get_times &&
            supported(egl_display, egl_surface, EGL_DISPLAY_PRESENT_TIME_ANDROID) &&
            eglSurfaceAttrib(egl_display, egl_surface, EGL_TIMESTAMPS_ANDROID, EGL_TRUE)) {
            next_frame_id = get_id;
            frame_timestamps = get_times;
        }
        __android_log_print(ANDROID_LOG_DEBUG, kFrameLatencyTag, "presentSupported %d",
                            frame_timestamps != nullptr);
    }

    void collect_present_timestamps() {
        const EGLint name = EGL_DISPLAY_PRESENT_TIME_ANDROID;
        const long long now = monotonic_ns();
        for (auto it = present_samples.begin(); it != present_samples.end();) {
            EGLnsecsANDROID present_ns = EGL_TIMESTAMP_INVALID_ANDROID;
            if (frame_timestamps(egl_display, egl_surface, it->frame_id, 1, &name, &present_ns) &&
                present_ns == EGL_TIMESTAMP_PENDING_ANDROID && now - it->swap_end_ns < 500'000'000) {
                ++it;
                continue;
            }
            __android_log_print(ANDROID_LOG_DEBUG, kFrameLatencyTag, "present %llu %llu %lld",
                                it->epoch, it->seq, static_cast<long long>(present_ns));
            it = present_samples.erase(it);
        }
    }

    void destroy_egl() {
        destroy_egl_surface();
        if (egl_display != EGL_NO_DISPLAY) {
            if (egl_context != EGL_NO_CONTEXT) {
                eglDestroyContext(egl_display, egl_context);
                egl_context = EGL_NO_CONTEXT;
            }
            eglTerminate(egl_display);
            egl_display = EGL_NO_DISPLAY;
        }
        gl_program = 0;
    }

    void set_surface(ANativeWindow* new_window, int32_t width, int32_t height) {
        std::unique_lock<std::mutex> lock(render_mutex);
        if (requested_window) ANativeWindow_release(requested_window);
        requested_window = new_window;
        requested_width = width;
        requested_height = height;
        const uint64_t request = ++surface_request;
        if (!new_window) has_current_frame = false;
        render_cv.notify_one();
        if (!new_window || socket_addr.empty()) {
            render_cv.wait(lock, [&] { return surface_applied >= request; });
        }
    }

    bool submit_local(Buffer buffer, uint32_t width, uint32_t height) {
        uint64_t id = 0;
        AHardwareBuffer_getId(buffer.get(), &id);
        PresenterPacketHeader header{};
        header.width = width;
        header.height = height;
        header.slot = static_cast<int32_t>(id % 4);
        auto frame = std::make_unique<Frame>(header, std::move(buffer), -1, *this, 0, 0);
        frame->local_completion = std::make_unique<std::promise<bool>>();
        auto completion = frame->local_completion->get_future();
        {
            std::lock_guard<std::mutex> lock(render_mutex);
            if (egl_surface == EGL_NO_SURFACE) return false;
            mailbox = std::move(frame);
        }
        render_cv.notify_one();
        return completion.get();
    }

    enum class DisplayState : jint { Disconnected, Waking, Showing };

    DisplayState display_state() {
        std::scoped_lock lock(input_mutex, render_mutex);
        if (!peer_connected) return DisplayState::Disconnected;
        return has_current_frame ? DisplayState::Showing : DisplayState::Waking;
    }

    void request_frame() {
        bool replay;
        {
            std::lock_guard<std::mutex> lock(render_mutex);
            replay = std::exchange(has_current_frame, false);
            ++frame_request;
        }
        if (replay) {
            replay_requested.store(true, std::memory_order_release);
            wake_receiver();
        }
    }

    void apply_surface(ANativeWindow* new_window, int32_t width, int32_t height) {
        if (window != new_window) {
            destroy_egl_surface();
            if (window) ANativeWindow_release(window);
            window = new_window;
        } else if (new_window) {
            ANativeWindow_release(new_window);
        }
        if (window && egl_surface == EGL_NO_SURFACE) {
            if (ensure_egl()) {
                egl_surface = eglCreateWindowSurface(egl_display, egl_config, window, nullptr);
                if (egl_surface != EGL_NO_SURFACE &&
                    eglMakeCurrent(egl_display, egl_surface, egl_surface, egl_context)) {
                    LOGI("Created EGLWindowSurface %dx%d", width, height);
                    if (trace_frames) enable_present_timestamps();
                    supports_release.store(create_sync && destroy_sync && dup_native_fence,
                                           std::memory_order_release);
                    replay_requested.store(true, std::memory_order_release);
                    wake_receiver();
                } else {
                    LOGE("EGL window setup failed: 0x%x", eglGetError());
                    destroy_egl();
                }
            } else {
                destroy_egl();
            }
        }
        surface_width = width;
        surface_height = height;
        std::lock_guard<std::mutex> geom_lock(geom_mutex);
        dst_w = 0;
        dst_h = 0;
    }

    void render_loop() {
        pthread_setname_np(pthread_self(), "SsalEglRender");
        uint64_t generation = 0;
        std::unique_lock<std::mutex> lock(render_mutex);
        while (!render_stopping.load(std::memory_order_acquire)) {
            const auto ready = [&] {
                return render_stopping.load(std::memory_order_acquire) ||
                    surface_request != surface_applied || generation != connection_generation ||
                    (egl_surface != EGL_NO_SURFACE && mailbox);
            };
            if (present_samples.empty()) {
                render_cv.wait(lock, ready);
            } else if (!render_cv.wait_for(lock, std::chrono::milliseconds(8), ready)) {
                lock.unlock();
                collect_present_timestamps();
                lock.lock();
                continue;
            }
            if (render_stopping.load(std::memory_order_acquire)) break;
            if (surface_request != surface_applied) {
                const auto request = surface_request;
                const auto width = requested_width;
                const auto height = requested_height;
                auto* next = std::exchange(requested_window, nullptr);
                lock.unlock();
                apply_surface(next, width, height);
                lock.lock();
                surface_applied = request;
                render_cv.notify_all();
                continue;
            }
            if (generation != connection_generation) {
                generation = connection_generation;
                lock.unlock();
                clear_textures();
                lock.lock();
                continue;
            }
            auto frame = std::move(mailbox);
            const auto request = surface_applied;
            const auto frame_requested = frame_request;
            lock.unlock();
            const bool drawn = draw_frame(*frame);
            frame->local_drawn = drawn;
            frame.reset();
            if (!present_samples.empty()) collect_present_timestamps();
            lock.lock();
            if (drawn && generation == connection_generation && request == surface_request &&
                frame_requested == frame_request) {
                has_current_frame = true;
            }
        }
        lock.unlock();
        destroy_egl();
        if (window) ANativeWindow_release(window);
        eglReleaseThread();
    }

    std::unique_ptr<Frame> decode_packet(const PresenterPacketHeader& hdr,
                                         const int32_t* ints,
                                         std::vector<int>& fds, uint64_t seq) {
        if (hdr.num_fds > 0 || hdr.num_ints > 0) {
            if (!create_from_handle) {
                close_fds(fds);
                return nullptr;
            }
            const size_t handle_bytes =
                sizeof(native_handle_t) + (hdr.num_fds + hdr.num_ints) * sizeof(int);
            auto* handle = static_cast<native_handle_t*>(std::calloc(1, handle_bytes));
            if (!handle) {
                close_fds(fds);
                return nullptr;
            }
            handle->version = sizeof(native_handle_t);
            handle->numFds = static_cast<int>(hdr.num_fds);
            handle->numInts = static_cast<int>(hdr.num_ints);
            for (uint32_t i = 0; i < hdr.num_fds; ++i) {
                handle->data[i] = fds[i];
            }
            for (uint32_t i = 0; i < hdr.num_ints; ++i) {
                handle->data[hdr.num_fds + i] = ints[i];
            }

            uint32_t aligned_stride = hdr.width;
            if (probed_width == hdr.width &&
                probed_height == hdr.height &&
                probed_format == hdr.format &&
                probed_stride > 0) {
                aligned_stride = probed_stride;
            } else {
                AHardwareBuffer_Desc probe_desc{};
                probe_desc.width = hdr.width;
                probe_desc.height = hdr.height;
                probe_desc.layers = 1;
                probe_desc.format = hdr.format;
                probe_desc.usage =
                    AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE |
                    AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER |
                    AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY |
                    (1ULL << 12);
                AHardwareBuffer* probe_ahb = nullptr;
                if (AHardwareBuffer_allocate(&probe_desc, &probe_ahb) == 0 && probe_ahb) {
                    AHardwareBuffer_describe(probe_ahb, &probe_desc);
                    aligned_stride = probe_desc.stride;
                    probed_width = hdr.width;
                    probed_height = hdr.height;
                    probed_format = hdr.format;
                    probed_stride = aligned_stride;
                    LOGI("Probed allocator %ux%u fmt=%u -> stride=%u",
                         probe_desc.width, probe_desc.height, probe_desc.format, aligned_stride);
                    AHardwareBuffer_release(probe_ahb);
                }
            }

            const uint32_t candidate_strides[] = {
                aligned_stride,
                hdr.width,
                (hdr.width + 31u) & ~31u,
                (hdr.width + 63u) & ~63u,
                (hdr.width + 127u) & ~127u,
            };
            const uint64_t candidate_usages[] = {
                AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE |
                    AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER |
                    AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY |
                    (1ULL << 12),
                AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER |
                    AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY |
                    (1ULL << 12),
                AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE |
                    AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER |
                    AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY,
                AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE |
                    AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER,
                0,
            };

            AHardwareBuffer* ahb = nullptr;
            int rc = -22;
            uint32_t used_stride = hdr.width;
            uint64_t used_usage = 0;
            int32_t used_method = kCreateFromHandleMethodClone;
            for (int32_t method : {kCreateFromHandleMethodClone, kCreateFromHandleMethodRegister}) {
                for (uint64_t usage : candidate_usages) {
                    for (uint32_t stride : candidate_strides) {
                        AHardwareBuffer_Desc desc{};
                        desc.width = hdr.width;
                        desc.height = hdr.height;
                        desc.layers = 1;
                        desc.format = hdr.format;
                        desc.usage = usage;
                        desc.stride = stride;
                        rc = create_from_handle(&desc, handle, method, &ahb);
                        if (rc == 0 && ahb) {
                            used_stride = stride;
                            used_usage = usage;
                            used_method = method;
                            break;
                        }
                        ahb = nullptr;
                    }
                    if (ahb) {
                        break;
                    }
                }
                if (ahb) {
                    break;
                }
            }
            if (rc != 0 || !ahb) {
                std::free(handle);
            }
            if (rc != 0 || !ahb || used_method == kCreateFromHandleMethodClone) {
                for (uint32_t i = 0; i < hdr.num_fds; ++i) {
                    close(fds[i]);
                    fds[i] = -1;
                }
            }
            if (rc != 0 || !ahb) {
                AHardwareBuffer_Desc probe_desc{};
                probe_desc.width = hdr.width;
                probe_desc.height = hdr.height;
                probe_desc.layers = 1;
                probe_desc.format = hdr.format;
                probe_desc.usage = AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE |
                                   AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER |
                                   AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY;
                AHardwareBuffer* probe_ahb = nullptr;
                if (AHardwareBuffer_allocate(&probe_desc, &probe_ahb) == 0 && probe_ahb) {
                    AHardwareBuffer_describe(probe_ahb, &probe_desc);
                    LOGE("Probe allocate %ux%u -> stride=%u usage=0x%llx",
                         probe_desc.width, probe_desc.height, probe_desc.stride,
                         static_cast<unsigned long long>(probe_desc.usage));
                    AHardwareBuffer_release(probe_ahb);
                }
                std::string ints_str;
                for (uint32_t i = 0; i < hdr.num_ints && i < 16; ++i) {
                    char buf[24];
                    snprintf(buf, sizeof(buf), "%s%d", i ? "," : "", ints[i]);
                    ints_str += buf;
                }
                LOGE("AHardwareBuffer_createFromHandle failed: rc=%d slot=%d %ux%u fmt=%u fds=%u ints=%u [%s]",
                     rc, hdr.slot, hdr.width, hdr.height, hdr.format, hdr.num_fds, hdr.num_ints, ints_str.c_str());
                if (hdr.has_fence && !fds.empty() && fds.back() >= 0) {
                    close(fds.back());
                }
                slot_cache.erase(hdr.slot);
                return nullptr;
            }

            slot_cache[hdr.slot] = Buffer(ahb, AHardwareBuffer_release);
            LOGI("Imported AHardwareBuffer slot=%d %ux%u stride=%u usage=0x%llx fmt=%u",
                 hdr.slot, hdr.width, hdr.height, used_stride,
                 static_cast<unsigned long long>(used_usage), hdr.format);
        }


        const auto it = slot_cache.find(hdr.slot);
        const int fence = hdr.has_fence ? fds.back() : -1;
        if (it == slot_cache.end()) {
            if (fence >= 0) close(fence);
            return nullptr;
        }
        return std::make_unique<Frame>(hdr, it->second, fence, *this, peer_epoch, seq);
    }

    GLuint texture_for(const Frame& frame) {
        auto found = textures.find(frame.header.slot);
        if (found != textures.end()) {
            if (found->second.buffer == frame.buffer) return found->second.texture;
            uint64_t current_id, cached_id;
            if (frame.local_completion && AHardwareBuffer_getId(frame.buffer.get(), &current_id) == 0 &&
                AHardwareBuffer_getId(found->second.buffer.get(), &cached_id) == 0 && current_id == cached_id) {
                return found->second.texture;
            }
            destroy_slot(found->second);
            textures.erase(found);
        }

        EGLClientBuffer client = pfn_eglGetNativeClientBufferANDROID(frame.buffer.get());
        if (!client) return 0;
        const EGLint attrs[] = {EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE};
        EGLImageKHR image = pfn_eglCreateImageKHR(
            egl_display, EGL_NO_CONTEXT, EGL_NATIVE_BUFFER_ANDROID, client, attrs);
        if (image == EGL_NO_IMAGE_KHR) {
            LOGE("eglCreateImageKHR failed: 0x%x", eglGetError());
            return 0;
        }
        GLuint texture = 0;
        glGenTextures(1, &texture);
        glBindTexture(GL_TEXTURE_EXTERNAL_OES, texture);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        pfn_glEGLImageTargetTexture2DOES(GL_TEXTURE_EXTERNAL_OES, image);
        if (!texture || glGetError() != GL_NO_ERROR) {
            glDeleteTextures(1, &texture);
            pfn_eglDestroyImageKHR(egl_display, image);
            return 0;
        }
        textures.emplace(frame.header.slot, CachedSlot{frame.buffer, image, texture});
        LOGI("Cached EGL image for slot %d", frame.header.slot);
        return texture;
    }

    bool draw_frame(Frame& frame) {
        const auto& hdr = frame.header;
        const long long draw_ns = frame.received_ns ? monotonic_ns() : 0;
        if (surface_width <= 0 || surface_height <= 0 || !ensure_gl_resources()) return false;
        if (frame.fence >= 0 && create_sync && wait_sync && destroy_sync) {
            const EGLint attrs[] = {
                EGL_SYNC_NATIVE_FENCE_FD_ANDROID, std::exchange(frame.fence, -1), EGL_NONE};
            EGLSyncKHR sync = create_sync(egl_display, EGL_SYNC_NATIVE_FENCE_ANDROID, attrs);
            if (sync != EGL_NO_SYNC_KHR) {
                wait_sync(egl_display, sync, 0);
                destroy_sync(egl_display, sync);
            }
        }
        const GLuint texture = texture_for(frame);
        if (!texture) return false;
        int32_t cur_dst_w = surface_width;
        int32_t cur_dst_h = surface_height;
        if (hdr.width > 0 && hdr.height > 0) {
            const int64_t lhs = static_cast<int64_t>(surface_width) * hdr.height;
            const int64_t rhs = static_cast<int64_t>(surface_height) * hdr.width;
            if (lhs > rhs) {
                cur_dst_w = static_cast<int32_t>(rhs / hdr.height);
            } else if (lhs < rhs) {
                cur_dst_h = static_cast<int32_t>(lhs / hdr.width);
            }
        }
        const int32_t cur_dst_x = (surface_width - cur_dst_w) / 2;
        const int32_t cur_dst_y = (surface_height - cur_dst_h) / 2;
        {
            std::lock_guard<std::mutex> geom_lock(geom_mutex);
            guest_width = hdr.width;
            guest_height = hdr.height;
            dst_x = cur_dst_x;
            dst_y = cur_dst_y;
            dst_w = cur_dst_w;
            dst_h = cur_dst_h;
        }

        glViewport(0, 0, surface_width, surface_height);
        glClearColor(0.0f, 0.0f, 0.0f, 1.0f);
        glClear(GL_COLOR_BUFFER_BIT);

        const int32_t gl_y = surface_height - cur_dst_y - cur_dst_h;
        glViewport(cur_dst_x, gl_y, cur_dst_w, cur_dst_h);

        glUseProgram(gl_program);
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_EXTERNAL_OES, texture);
        glUniform1i(gl_tex_loc, 0);

        if (frame.seq && !supports_release.load(std::memory_order_acquire)) return false;
        const auto seq = std::exchange(frame.seq, 0);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        if (seq) export_release(frame, seq);
        if (frame.local_completion) glFinish();

        EGLuint64KHR frame_id = 0;
        const bool track_present = draw_ns && seq && next_frame_id &&
            next_frame_id(egl_display, egl_surface, &frame_id);
        const long long swap_begin_ns = draw_ns ? monotonic_ns() : 0;
        if (!eglSwapBuffers(egl_display, egl_surface)) {
            LOGE("eglSwapBuffers failed: 0x%x", eglGetError());
            return false;
        }
        if (draw_ns && seq) {
            const long long swap_end_ns = monotonic_ns();
            const auto epoch_key = static_cast<unsigned long long>(frame.epoch);
            const auto seq_key = static_cast<unsigned long long>(seq);
            __android_log_print(ANDROID_LOG_DEBUG, kFrameLatencyTag,
                                "frame %llu %llu %lld %lld %lld %lld", epoch_key, seq_key,
                                frame.received_ns, draw_ns, swap_begin_ns, swap_end_ns);
            if (track_present && present_samples.size() < 32) {
                present_samples.push_back({epoch_key, seq_key, frame_id, swap_end_ns});
            }
        }
        return true;
    }


    void export_release(const Frame& frame, uint64_t seq) {
        EGLSyncKHR sync = create_sync(egl_display, EGL_SYNC_NATIVE_FENCE_ANDROID, nullptr);
        if (sync != EGL_NO_SYNC_KHR) {
            glFlush();
            int fd = dup_native_fence(egl_display, sync);
            destroy_sync(egl_display, sync);
            if (fd >= 0) {
                queue_release(frame.epoch, frame.header.slot, seq, fd);
                return;
            }
        }
        LOGE("Could not export GPU release slot=%d seq=%llu", frame.header.slot,
             static_cast<unsigned long long>(seq));
    }

    void queue_release(uint64_t epoch, int32_t slot, uint64_t seq, int fence) {
        auto completion = std::make_unique<Completion>(slot, seq, fence);
        std::lock_guard<std::mutex> lock(input_mutex);
        if (!peer_connected || peer_epoch != epoch) return;
        release_queue.push_back(std::move(completion));
        wake_receiver();
    }

    static ssize_t send_release(int sock, const Completion& release) {
        iovec iov{const_cast<Release*>(&release.packet), sizeof(Release)};
        msghdr msg{};
        msg.msg_iov = &iov;
        msg.msg_iovlen = 1;
        alignas(cmsghdr) char control[CMSG_SPACE(sizeof(int))]{};
        if (release.fence >= 0) {
            msg.msg_control = control;
            msg.msg_controllen = sizeof(control);
            auto* cmsg = CMSG_FIRSTHDR(&msg);
            cmsg->cmsg_level = SOL_SOCKET;
            cmsg->cmsg_type = SCM_RIGHTS;
            cmsg->cmsg_len = CMSG_LEN(sizeof(int));
            std::memcpy(CMSG_DATA(cmsg), &release.fence, sizeof(int));
        }
        return sendmsg(sock, &msg, MSG_DONTWAIT | MSG_NOSIGNAL);
    }

    void set_display_info(uint32_t width, uint32_t height, uint32_t refresh_mhz,
                          int64_t expected_present_ns) {
        if (!width || !height || !refresh_mhz) return;
        std::lock_guard<std::mutex> lock(input_mutex);
        display_info = DisplayTiming{
            {kDisplayMagic, kPacketVersion, width, height, refresh_mhz},
            {kVsyncMagic, refresh_mhz, expected_present_ns},
        };
        ++display_revision;
        wake_receiver();
    }

    void send_touch(int32_t action,
                    int32_t pointer_count,
                    int64_t down_time_ms,
                    int64_t event_time_ms,
                    const int32_t* ids,
                    const float* xs,
                    const float* ys,
                    const float* pressures) {
        const auto count = static_cast<uint32_t>(pointer_count);
        Input packet{{kTouchMagic, kTouchVersion, action, count, down_time_ms, event_time_ms}, {}};
        for (uint32_t i = 0; i < count; ++i) {
            packet.pointers[i] = {ids[i], xs[i], ys[i], pressures[i]};
        }
        std::lock_guard<std::mutex> lock(input_mutex);
        if (!peer_connected) return;
        if (packet.is_move() && !input_queue.empty() && input_queue.back().is_move()) {
            input_queue.back() = packet;
        } else {
            if (input_queue.size() >= 64) {
                auto move = std::find_if(input_queue.begin(), input_queue.end(),
                                         [](const Input& entry) { return entry.is_move(); });
                if (move == input_queue.end()) {
                    LOGW("Touch queue full: action=%d", action);
                    return;
                }
                input_queue.erase(move);
            }
            input_queue.push_back(packet);
        }
        wake_receiver();
    }

    void send_key(int32_t key_code, int64_t event_time_ms) {
        if (key_code <= 0) return;
        std::lock_guard<std::mutex> lock(input_mutex);
        if (!peer_connected) input_queue.clear();
        if (input_queue.size() >= 63) {
            LOGW("Input queue full: key=%d", key_code);
            return;
        }
        for (int32_t action : {0, 1}) {
            input_queue.push_back(
                {{kKeyMagic, kTouchVersion, action, static_cast<uint32_t>(key_code),
                  event_time_ms, event_time_ms}, {}});
        }
        wake_receiver();
    }

    bool prepare_input(Input& packet) {
        if (packet.header.magic != kTouchMagic) return true;
        uint32_t gw, gh;
        int32_t dx, dy, dw, dh;
        {
            std::lock_guard<std::mutex> lock(geom_mutex);
            gw = guest_width;
            gh = guest_height;
            dx = dst_x;
            dy = dst_y;
            dw = dst_w;
            dh = dst_h;
        }
        if (gw == 0 || gh == 0 || dw <= 0 || dh <= 0) return false;
        const float fw = static_cast<float>(gw);
        const float fh = static_cast<float>(gh);
        for (uint32_t i = 0; i < packet.header.pointer_count; ++i) {
            auto& point = packet.pointers[i];
            point.x = std::clamp((point.x - dx) * (fw / dw), 0.0f, fw);
            point.y = std::clamp((point.y - dy) * (fh / dh), 0.0f, fh);
        }
        return true;
    }

    void publish(std::unique_ptr<Frame> frame) {
        {
            std::lock_guard<std::mutex> lock(render_mutex);
            if (render_stopping.load(std::memory_order_acquire)) return;
            frame.swap(mailbox);
        }
        render_cv.notify_one();
    }

    void drain_wake() const {
        uint64_t ignored;
        while (read(wake_fd, &ignored, sizeof(ignored)) < 0 && errno == EINTR) {}
    }

    void serve_peer(int sock) {
        {
            std::lock_guard<std::mutex> lock(input_mutex);
            ++peer_epoch;
            peer_connected = true;
            fenced_peer = false;
            release_drained = false;
            if (supports_release.load(std::memory_order_acquire)) {
                replay_requested.store(true, std::memory_order_release);
            }
        }
        receive_from_peer(sock);
        {
            std::lock_guard<std::mutex> lock(input_mutex);
            peer_connected = false;
            input_queue.clear();
            release_queue.clear();
        }
        close_cv.notify_all();
        close(sock);
        clear_slot_cache();
    }

    void receive_from_peer(int sock) {
        std::vector<uint8_t> payload(
            sizeof(PresenterPacketHeader) + sizeof(uint64_t) + kMaxInts * sizeof(int32_t));
        std::vector<uint8_t> cmsg_buf(CMSG_SPACE(kMaxScmFds * sizeof(int)));

        std::unique_ptr<Frame> pending;
        std::optional<Input> outbound;
        bool input_prepared = false;
        bool release_announced = false;
        bool quiesce_sent = false;
        bool quiesced = false;
        std::unique_ptr<Completion> completion;
        uint64_t sent_display_revision = 0;
        while (running.load(std::memory_order_acquire)) {
            std::optional<DisplayTiming> display;
            uint64_t revision = 0;
            bool quiesce = false;
            {
                std::lock_guard<std::mutex> lock(input_mutex);
                if (!completion && !release_queue.empty()) {
                    completion = std::move(release_queue.front());
                    release_queue.pop_front();
                }
                if (quiesced && !completion && release_queue.empty()) {
                    release_drained = true;
                    close_cv.notify_all();
                }
                quiesce = fenced_peer && !quiesce_sent &&
                    render_stopping.load(std::memory_order_acquire);
                revision = display_revision;
                if (revision != sent_display_revision) display = display_info;
                if (!outbound && !input_queue.empty()) {
                    outbound = input_queue.front();
                    input_queue.pop_front();
                }
            }
            if (outbound && !input_prepared) {
                if (!prepare_input(*outbound)) {
                    outbound.reset();
                    continue;
                }
                input_prepared = true;
            }

            const bool replay = replay_requested.load(std::memory_order_acquire);
            const bool announce = !release_announced && supports_release.load(std::memory_order_acquire);
            const short interest = POLLIN | (outbound || display || replay || announce || completion || quiesce ? POLLOUT : 0);
            struct pollfd events[] = {
                {sock, interest, 0},
                {wake_fd, POLLIN, 0},
                {pending ? pending->fence : -1, POLLIN, 0},
            };
            if (poll(events, 3, wake_fd < 0 ? 250 : -1) < 0) {
                if (errno == EINTR) continue;
                break;
            }
            if (events[1].revents & POLLIN) drain_wake();
            if (!running.load(std::memory_order_acquire)) break;
            if (events[0].revents & (POLLHUP | POLLERR | POLLNVAL)) break;
            if ((events[0].revents & POLLOUT) && quiesce) {
                if (send(sock, "Q", 1, MSG_DONTWAIT | MSG_NOSIGNAL) >= 0) {
                    quiesce_sent = true;
                } else if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
                    break;
                }
            }
            if ((events[0].revents & POLLOUT) && announce) {
                if (send(sock, "F", 1, MSG_DONTWAIT | MSG_NOSIGNAL) >= 0) {
                    release_announced = true;
                } else if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
                    break;
                }
            }
            if ((events[0].revents & POLLOUT) && completion) {
                if (send_release(sock, *completion) >= 0) {
                    completion.reset();
                } else if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
                    break;
                }
            }
            if ((events[0].revents & POLLOUT) && display &&
                send(sock, &display->mode, sizeof(DisplayInfo), MSG_DONTWAIT | MSG_NOSIGNAL) >= 0 &&
                (display->anchor.expected_present_ns <= 0 ||
                 send(sock, &display->anchor, sizeof(VsyncAnchor), MSG_DONTWAIT | MSG_NOSIGNAL) >= 0)) {
                sent_display_revision = revision;
            }
            if ((events[0].revents & POLLOUT) && replay && (!announce || release_announced) &&
                replay_requested.exchange(false, std::memory_order_acq_rel)) {
                if (send(sock, "R", 1, MSG_DONTWAIT | MSG_NOSIGNAL) < 0 &&
                    (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) {
                    replay_requested.store(true, std::memory_order_release);
                }
            }
            if (outbound && (events[0].revents & POLLOUT)) {
                const size_t size = sizeof(TouchPacketHeader) +
                    (outbound->header.magic == kTouchMagic ?
                         outbound->header.pointer_count * sizeof(TouchPointer) : 0);
                if (send(sock, &*outbound, size, MSG_DONTWAIT | MSG_NOSIGNAL) >= 0) {
                    outbound.reset();
                    input_prepared = false;
                } else if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
                    break;
                }
            }

            // Keep unsignaled fences out of the host GPU queue, even during guest failure.
            if (events[2].revents) {
                sync_file_info info{};
                if ((events[2].revents & POLLIN) &&
                    ioctl(pending->fence, SYNC_IOC_FILE_INFO, &info) == 0 && info.status == 1) {
                    publish(std::move(pending));
                } else {
                    pending.reset();
                }
            }
            if (!(events[0].revents & POLLIN)) continue;
            struct iovec iov { payload.data(), payload.size() };
            struct msghdr msg {};
            msg.msg_iov = &iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg_buf.data();
            msg.msg_controllen = cmsg_buf.size();

            ssize_t n = recvmsg(sock, &msg, MSG_CMSG_CLOEXEC | MSG_DONTWAIT);
            if (n < 0) {
                if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
                    continue;
                }
                LOGW("recvmsg failed: errno=%d", errno);
                break;
            }
            const long long received_ns = trace_frames ? monotonic_ns() : 0;
            std::vector<int> fds;
            for (struct cmsghdr* cmsg = CMSG_FIRSTHDR(&msg);
                 cmsg != nullptr;
                 cmsg = CMSG_NXTHDR(&msg, cmsg)) {
                if (cmsg->cmsg_level == SOL_SOCKET && cmsg->cmsg_type == SCM_RIGHTS) {
                    size_t count = (cmsg->cmsg_len - CMSG_LEN(0)) / sizeof(int);
                    const auto* data = reinterpret_cast<const int*>(CMSG_DATA(cmsg));
                    fds.insert(fds.end(), data, data + count);
                }
            }

            if (n == 0) {
                close_fds(fds);
                LOGI("Presenter socket closed by peer");
                break;
            }
            if (quiesce_sent && n == 1 && payload[0] == 'Q' && fds.empty() &&
                !(msg.msg_flags & (MSG_TRUNC | MSG_CTRUNC))) {
                quiesced = true;
                pending.reset();
                continue;
            }
            if (static_cast<size_t>(n) < sizeof(PresenterPacketHeader) ||
                (msg.msg_flags & (MSG_TRUNC | MSG_CTRUNC))) {
                close_fds(fds);
                continue;
            }

            PresenterPacketHeader hdr{};
            std::memcpy(&hdr, payload.data(), sizeof(hdr));
            const bool fenced = hdr.version == kReleaseVersion;
            const size_t header_size = sizeof(hdr) + (fenced ? sizeof(uint64_t) : 0);
            const size_t expected_bytes =
                header_size + static_cast<size_t>(hdr.num_ints) * sizeof(int32_t);
            const size_t expected_fds =
                static_cast<size_t>(hdr.num_fds) + (hdr.has_fence ? 1 : 0);

            if (hdr.magic != kPacketMagic || (hdr.version != kPacketVersion && !fenced) ||
                hdr.slot < 0 || hdr.width == 0 || hdr.height == 0 || hdr.has_fence > 1 ||
                hdr.num_fds > kMaxScmFds || hdr.num_ints > kMaxInts ||
                static_cast<size_t>(n) != expected_bytes ||
                fds.size() != expected_fds) {
                close_fds(fds);
                continue;
            }

            uint64_t seq = 0;
            if (fenced) {
                std::memcpy(&seq, payload.data() + sizeof(hdr), sizeof(seq));
                if (!seq) {
                    close_fds(fds);
                    continue;
                }
            }
            const auto* ints = reinterpret_cast<const int32_t*>(payload.data() + header_size);
            if (seq) {
                std::lock_guard<std::mutex> lock(input_mutex);
                fenced_peer = true;
            }
            auto frame = decode_packet(hdr, ints, fds, seq);
            if (!frame) {
                if (seq) queue_release(peer_epoch, hdr.slot, seq, -1);
                continue;
            }
            frame->received_ns = received_ns;
            pending.reset();
            if (frame->fence >= 0 && !render_stopping.load(std::memory_order_acquire)) {
                std::unique_ptr<Frame> dropped;
                {
                    std::lock_guard<std::mutex> lock(render_mutex);
                    dropped = std::move(mailbox);
                }
                pending = std::move(frame);
            } else {
                publish(std::move(frame));
            }
        }
    }

    void run_loop() {
        pthread_setname_np(pthread_self(), "SsalIpc");
        static const auto import_handle = load_create_from_handle();
        create_from_handle = import_handle;
        if (!socket_addr.empty() && socket_addr[0] == '@') {
            while (running.load(std::memory_order_acquire)) {
                int sock = connect_unix_seqpacket(socket_addr);
                if (sock < 0) {
                    struct pollfd wake {wake_fd, POLLIN, 0};
                    if (poll(&wake, 1, 200) > 0) drain_wake();
                    continue;
                }
                LOGI("Connected to presenter socket: %s", socket_addr.c_str());
                serve_peer(sock);
            }
            return;
        }

        int listener = bind_unix_seqpacket(socket_addr);
        if (listener < 0) {
            LOGE("bind_unix_seqpacket(%s) failed: errno=%d", socket_addr.c_str(), errno);
            return;
        }
        LOGI("Listening on presenter socket: %s", socket_addr.c_str());
        while (running.load(std::memory_order_acquire)) {
            struct pollfd events[] = {{listener, POLLIN, 0}, {wake_fd, POLLIN, 0}};
            if (poll(events, 2, wake_fd < 0 ? 250 : -1) < 0) {
                if (errno == EINTR) continue;
                break;
            }
            if (events[1].revents & POLLIN) drain_wake();
            if (!running.load(std::memory_order_acquire)) break;
            if (!(events[0].revents & POLLIN)) continue;
            int peer = accept4(listener, nullptr, nullptr, SOCK_CLOEXEC | SOCK_NONBLOCK);
            if (peer < 0) {
                if (errno != EINTR && errno != EAGAIN) LOGW("accept4 failed: errno=%d", errno);
                continue;
            }
            LOGI("Accepted presenter relay connection");
            serve_peer(peer);
        }
        close(listener);
    }

};

} // namespace

extern "C" {

JNIEXPORT jlong JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeCreate(
    JNIEnv* env, jobject /* thiz */, jstring socket_addr) {
    const char* chars = env->GetStringUTFChars(socket_addr, nullptr);
    std::string addr(chars ? chars : "");
    if (chars) {
        env->ReleaseStringUTFChars(socket_addr, chars);
    }
    auto* presenter = new NativePresenter(std::move(addr));
    return reinterpret_cast<jlong>(presenter);
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeSetSurface(
    JNIEnv* env, jobject /* thiz */, jlong handle, jobject surface, jint width, jint height) {
    auto* presenter = reinterpret_cast<NativePresenter*>(handle);
    if (!presenter) {
        return;
    }
    ANativeWindow* window = surface ? ANativeWindow_fromSurface(env, surface) : nullptr;
    presenter->set_surface(window, width, height);
}

JNIEXPORT jint JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeDisplayState(
    JNIEnv*, jobject, jlong handle) {
    auto* presenter = reinterpret_cast<NativePresenter*>(handle);
    return static_cast<jint>(presenter->display_state());
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeRequestFrame(
    JNIEnv*, jobject, jlong handle) {
    auto* presenter = reinterpret_cast<NativePresenter*>(handle);
    presenter->request_frame();
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeSetDisplayInfo(
    JNIEnv* /* env */, jobject /* thiz */, jlong handle, jint width, jint height, jint refresh_mhz,
    jlong expected_present_ns) {
    auto* presenter = reinterpret_cast<NativePresenter*>(handle);
    if (presenter && width > 0 && height > 0 && refresh_mhz > 0) {
        presenter->set_display_info(width, height, refresh_mhz, expected_present_ns);
    }
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeSendTouch(
    JNIEnv* env,
    jobject /* thiz */,
    jlong handle,
    jint action,
    jint pointer_count,
    jlong down_time_ms,
    jlong event_time_ms,
    jintArray ids_arr,
    jfloatArray xs_arr,
    jfloatArray ys_arr,
    jfloatArray pressures_arr) {
    auto* presenter = reinterpret_cast<NativePresenter*>(handle);
    if (!presenter || pointer_count <= 0) {
        return;
    }
    const jsize count = std::min(
        static_cast<jsize>(pointer_count),
        static_cast<jsize>(kMaxTouchPointers));
    if (env->GetArrayLength(ids_arr) < count ||
        env->GetArrayLength(xs_arr) < count ||
        env->GetArrayLength(ys_arr) < count ||
        env->GetArrayLength(pressures_arr) < count) {
        return;
    }
    jint ids[kMaxTouchPointers];
    jfloat xs[kMaxTouchPointers];
    jfloat ys[kMaxTouchPointers];
    jfloat pressures[kMaxTouchPointers];
    env->GetIntArrayRegion(ids_arr, 0, count, ids);
    env->GetFloatArrayRegion(xs_arr, 0, count, xs);
    env->GetFloatArrayRegion(ys_arr, 0, count, ys);
    env->GetFloatArrayRegion(pressures_arr, 0, count, pressures);
    presenter->send_touch(
        action, count, down_time_ms, event_time_ms, ids, xs, ys, pressures);
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeSendKey(
    JNIEnv* /* env */, jobject /* thiz */, jlong handle, jint key_code, jlong event_time_ms) {
    auto* presenter = reinterpret_cast<NativePresenter*>(handle);
    if (presenter) {
        presenter->send_key(key_code, event_time_ms);
    }
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_NativePresenter_nativeDestroy(
    JNIEnv* /* env */, jobject /* thiz */, jlong handle) {
    auto* presenter = reinterpret_cast<NativePresenter*>(handle);
    delete presenter;
}

JNIEXPORT jlong JNICALL
Java_alyac_android_ssalsurface_AppTaskHostBridge_nativeCreateFrameRenderer(JNIEnv*, jobject) {
    return reinterpret_cast<jlong>(new NativePresenter(""));
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_AppTaskHostBridge_nativeSetFrameSurface(
        JNIEnv* env, jobject, jlong renderer, jobject surface, jint width, jint height) {
    auto* presenter = reinterpret_cast<NativePresenter*>(renderer);
    presenter->set_surface(surface ? ANativeWindow_fromSurface(env, surface) : nullptr, width, height);
}

JNIEXPORT jboolean JNICALL
Java_alyac_android_ssalsurface_AppTaskHostBridge_nativeReceiveFrame(
        JNIEnv* env, jobject, jint fd, jlong renderer, jint width, jint height) {
    pollfd ready{fd, POLLIN, 0};
    AHardwareBuffer* buffer = nullptr;
    if (fd < 0 || poll(&ready, 1, 1000) <= 0 || !(ready.revents & POLLIN) ||
        AHardwareBuffer_recvHandleFromUnixSocket(fd, &buffer) != 0 || !buffer) {
        jclass error = env->FindClass("java/io/IOException");
        if (error) env->ThrowNew(error, "Could not receive app frame hardware buffer");
        return JNI_FALSE;
    }
    NativePresenter::Buffer received(buffer, AHardwareBuffer_release);
    AHardwareBuffer_Desc desc{};
    AHardwareBuffer_describe(buffer, &desc);
    if (width <= 0 || height <= 0 || desc.width != static_cast<uint32_t>(width) ||
        desc.height != static_cast<uint32_t>(height) || desc.layers != 1 ||
        desc.format != AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM ||
        !(desc.usage & AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE) ||
        (desc.usage & AHARDWAREBUFFER_USAGE_PROTECTED_CONTENT)) return JNI_FALSE;
    if (!renderer) return JNI_TRUE;
    return reinterpret_cast<NativePresenter*>(renderer)->submit_local(std::move(received), desc.width, desc.height);
}

JNIEXPORT void JNICALL
Java_alyac_android_ssalsurface_AppTaskHostBridge_nativeDestroyFrameRenderer(JNIEnv*, jobject, jlong renderer) {
    delete reinterpret_cast<NativePresenter*>(renderer);
}

} // extern "C"

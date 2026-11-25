#include <android/log.h>
#include <dlfcn.h>
#include <stdlib.h>

static __android_logger_function guest_logger;

static void session_log_message(const struct __android_log_message* message) {
    __android_log_stderr_logger(message);
    if (!guest_logger) return;

    // The raw liblog writer expects a tag even when the public write API receives NULL.
    struct __android_log_message tagged = *message;
    if (!tagged.tag) {
        const char* program = getprogname();
        tagged.tag = program ? program : "ssal";
    }
    guest_logger(&tagged);
}

void __android_log_write_log_message(struct __android_log_message* message) {
    session_log_message(message);
}
void __android_log_logd_logger(const struct __android_log_message* message) {
    session_log_message(message);
}

// Mirror only when the launcher has provisioned a private Guest logd socket.
__attribute__((constructor)) static void session_logger(void) {
    if (getenv("SSAL_GUEST_LOGD")) {
        guest_logger = (__android_logger_function)dlsym(RTLD_NEXT, "__android_log_logd_logger");
    }
    __android_log_set_logger(session_log_message);
    __android_log_set_minimum_priority(ANDROID_LOG_VERBOSE);
}

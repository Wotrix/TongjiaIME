// nian-ime-core/src/base/logger.cpp
#include "base/logger.h"

namespace nian::base {

static LogCallback g_log_callback = nullptr;
static void* g_log_user_data = nullptr;

void SetLogCallback(LogCallback callback, void* user_data) {
    g_log_callback = callback;
    g_log_user_data = user_data;
}

LogCallback GetLogCallback() {
    return g_log_callback;
}

void Log(LogLevel level, const char* message, size_t len) {
    if (g_log_callback) {
        g_log_callback(level, message, len, g_log_user_data);
    }
}

} // namespace nian::base

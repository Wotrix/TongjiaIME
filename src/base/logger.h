// nian-ime-core/src/base/logger.h





#ifndef NIAN_BASE_LOGGER_H_
#define NIAN_BASE_LOGGER_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>



namespace nian::base {

enum class LogLevel : int {
    Debug = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
    Fatal = 4
};






using LogCallback = void(*)(LogLevel level, const char* message, size_t len, void* user_data);


void SetLogCallback(LogCallback callback, void* user_data);


LogCallback GetLogCallback();


void Log(LogLevel level, const char* message, size_t len);


#define NIAN_LOG_DEBUG(msg) ::nian::base::Log(::nian::base::LogLevel::Debug, msg, sizeof(msg) - 1)
#define NIAN_LOG_INFO(msg)  ::nian::base::Log(::nian::base::LogLevel::Info, msg, sizeof(msg) - 1)
#define NIAN_LOG_WARN(msg)  ::nian::base::Log(::nian::base::LogLevel::Warn, msg, sizeof(msg) - 1)
#define NIAN_LOG_ERROR(msg) ::nian::base::Log(::nian::base::LogLevel::Error, msg, sizeof(msg) - 1)

} // namespace nian::base

#endif // NIAN_BASE_LOGGER_H_

// nian-ime-core/src/base/status.h



#ifndef NIAN_BASE_STATUS_H_
#define NIAN_BASE_STATUS_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>

namespace nian::base {


using Status = int32_t;


constexpr Status kOk                     = 0;
constexpr Status kInvalidParam           = -1;
constexpr Status kOutOfMemory            = -2;
constexpr Status kNotInitialized         = -3;


constexpr Status kEngineError            = -100;
constexpr Status kEngineNotReady         = -101;


constexpr Status kAiError                = -200;
constexpr Status kAiUnavailable          = -201;
constexpr Status kAiTimeout              = -202;
constexpr Status kAiCanceled             = -203;


constexpr Status kVoiceError             = -300;
constexpr Status kVoiceRecognizerError   = -301;
constexpr Status kVoiceCaptureError      = -302;
constexpr Status kVoiceNetworkError      = -303;

} // namespace nian::base


namespace nian {
    using base::Status;
}

#endif // NIAN_BASE_STATUS_H_

// nian-ime-core/src/voice/recognizer_interface.h




#ifndef NIAN_VOICE_RECOGNIZER_INTERFACE_H_
#define NIAN_VOICE_RECOGNIZER_INTERFACE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::voice {

    using base::Status;


struct AudioFrame {
    const int16_t* samples;
    size_t sample_count;
    uint32_t sample_rate;
};


using RecognitionCallback = void(*)(const char* text, size_t len, bool is_final, void* user_data);


class IRecognizer {
public:
    virtual ~IRecognizer() = default;

    virtual Status Init(uint32_t sample_rate) = 0;
    virtual Status Start(RecognitionCallback callback, void* user_data) = 0;
    virtual Status FeedAudio(const AudioFrame& frame) = 0;
    virtual Status Stop() = 0;
    virtual void Cancel() = 0;
    virtual void Destroy() = 0;
};


using CreateRecognizerFunc = IRecognizer*(*)();

} // namespace nian::voice

#endif // NIAN_VOICE_RECOGNIZER_INTERFACE_H_

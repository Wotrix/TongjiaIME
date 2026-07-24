// nian-ime-core/src/voice/post_processor.h





#ifndef NIAN_VOICE_POST_PROCESSOR_H_
#define NIAN_VOICE_POST_PROCESSOR_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "ai/ai_enhancer_interface.h"
#include "base/status.h"


namespace nian::voice {

    using base::Status;

struct PostProcessConfig {
    bool remove_filler = true;
    bool add_punctuation = true;
    bool enable_ai_polish = false;
};

class PostProcessor {
public:
    explicit PostProcessor(ai::IAiEnhancer* enhancer);

    Status ProcessSync(
        const char* raw_text,
        size_t raw_len,
        char* output,
        size_t buf_len,
        size_t* written,
        const PostProcessConfig& config
    );

    Status ProcessAsync(
        const char* raw_text,
        size_t raw_len,
        ai::AiResultCallback callback,
        void* user_data,
        const PostProcessConfig& config
    );

private:
    ai::IAiEnhancer* enhancer_;
};

} // namespace nian::voice

#endif // NIAN_VOICE_POST_PROCESSOR_H_

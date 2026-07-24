// nian-ime-core/src/voice/post_processor.cpp
#include "voice/post_processor.h"
#include "base/logger.h"

namespace nian::voice {

PostProcessor::PostProcessor(ai::IAiEnhancer* enhancer)
    : enhancer_(enhancer) {
    (void)enhancer;
}

Status PostProcessor::ProcessSync(
    const char* raw_text, size_t raw_len,
    char* output, size_t buf_len, size_t* written,
    const PostProcessConfig& config) {
    NIAN_LOG_INFO("PostProcessor::ProcessSync called");
    (void)config;

    size_t copy_len = (raw_len < buf_len - 1) ? raw_len : buf_len - 1;
    for (size_t i = 0; i < copy_len; ++i) {
        output[i] = raw_text[i];
    }
    output[copy_len] = '\0';
    if (written) *written = copy_len;
    return base::kOk;
}

Status PostProcessor::ProcessAsync(
    const char* raw_text, size_t raw_len,
    ai::AiResultCallback callback, void* user_data,
    const PostProcessConfig& config) {
    NIAN_LOG_INFO("PostProcessor::ProcessAsync called");

    if (config.enable_ai_polish && enhancer_) {
        return enhancer_->AsyncEnhance(raw_text, raw_len,
            "voice_postprocess", 18, callback, user_data);
    }


    if (callback) callback(raw_text, raw_len, user_data);
    return base::kOk;
}

} // namespace nian::voice

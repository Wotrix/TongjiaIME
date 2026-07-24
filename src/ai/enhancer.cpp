// nian-ime-core/src/ai/enhancer.cpp
#include "ai/ai_enhancer_interface.h"
#include "ai/adapter_interface.h"
#include "base/logger.h"
#include <memory>

namespace nian::ai {

class AiEnhancerImpl : public IAiEnhancer {
public:
    AiEnhancerImpl() = default;

    Status Enhance(const char* input, size_t input_len,
                           const char* scene, size_t scene_len,
                           char* output, size_t output_buf_len,
                           size_t* output_written) override {
        NIAN_LOG_INFO("AiEnhancer::Enhance called");
        (void)input;
        (void)input_len;
        (void)scene;
        (void)scene_len;
        (void)output;
        (void)output_buf_len;

        if (output_written) *output_written = 0;
        return base::kOk;
    }

    Status AsyncEnhance(const char* input, size_t input_len,
                                const char* scene, size_t scene_len,
                                AiResultCallback callback, void* user_data) override {
        NIAN_LOG_INFO("AiEnhancer::AsyncEnhance called");
        (void)input;
        (void)input_len;
        (void)scene;
        (void)scene_len;

        if (callback) callback(nullptr, 0, user_data);
        return base::kOk;
    }

    void Cancel() override {
        NIAN_LOG_INFO("AiEnhancer::Cancel called");
    }
};

IAiEnhancer* CreateAiEnhancer() { return new AiEnhancerImpl(); }
void DestroyAiEnhancer(IAiEnhancer* instance) { delete instance; }

} // namespace nian::ai

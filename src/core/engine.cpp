// nian-ime-core/src/core/engine.cpp
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include "core/engine.h"
#include "ai/ai_enhancer_interface.h"
#include "base/logger.h"

namespace nian::core {

static Engine* g_instance = nullptr;

Engine* Engine::GetInstance() {
    if (!g_instance) {
        g_instance = new Engine();
    }
    return g_instance;
}

Status Engine::Init(const EngineConfig& config) {
    NIAN_LOG_INFO("Engine::Init called");

    if (initialized_) return base::kOk;


    if (config.enable_ai) {
        ai_enhancer_.reset(ai::CreateAiEnhancer());
    }

    initialized_ = true;
    return base::kOk;
}

void Engine::Shutdown() {
    NIAN_LOG_INFO("Engine::Shutdown called");
    ai_enhancer_.reset();
    initialized_ = false;
}

ai::IAiEnhancer* Engine::GetAiEnhancer() const {
    return ai_enhancer_.get();
}

void Engine::SetVoiceRecognizerFactory(CreateRecognizerFunc factory) {
    voice_factory_ = factory;
}

CreateRecognizerFunc Engine::GetVoiceRecognizerFactory() const {
    return voice_factory_;
}

} // namespace nian::core

// nian-ime-core/src/core/engine.cpp
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include "core/engine.h"
#include "ai/ai_enhancer_interface.h"
#include "engine/nian_dict_embedded.h"
#include "input/lexicon/dictionary.h"
#include "input/analyzer/resources.h"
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

    // Initialize dictionary
    if (config.dict_path.empty()) {
        dictionary_.reset(engine::CreateDictEmbedded(), engine::DestroyDict);
        dictionary_->open("");
    } else {
        auto* lex = input::lexicon::CreateLexiconDict();
        if (!lex->open(config.dict_path)) {
            delete lex;
            return base::kEngineError;
        }
        dictionary_.reset(lex, engine::DestroyDict);
    }

    // Initialize analyzer resources
    analyzer_resources_ = input::analyzer::CreateDefaultAnalyzerResources();
    if (!analyzer_resources_) {
        dictionary_.reset();
        return base::kEngineError;
    }

    if (config.enable_ai) {
        ai_enhancer_.reset(ai::CreateAiEnhancer());
    }

    initialized_ = true;
    return base::kOk;
}

void Engine::Shutdown() {
    NIAN_LOG_INFO("Engine::Shutdown called");
    ai_enhancer_.reset();
    dictionary_.reset();
    analyzer_resources_.reset();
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

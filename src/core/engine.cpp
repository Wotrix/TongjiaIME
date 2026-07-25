// nian-ime-core/src/core/engine.cpp
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include "core/engine.h"
#include "ai/ai_enhancer_interface.h"
#include "engine/nian_dict_embedded.h"
#include "input/lexicon/composite_dictionary.h"
#include "input/lexicon/dictionary.h"
#include "input/lexicon/static_dictionary.h"
#include "input/analyzer/resources.h"
#include "input/language/language_model_manager.h"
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

    // Production dictionaries are supplied by the platform-owned resource
    // provider. The core never maps or opens ndict files directly.
    if (!config.static_dictionary_resources.empty()) {
        if (!config.dictionary_resource_provider) {
            return base::kInvalidParam;
        }
        std::vector<std::shared_ptr<engine::IDict>> dictionaries;
        dictionaries.reserve(config.static_dictionary_resources.size());
        for (const std::string& resource_id : config.static_dictionary_resources) {
            auto dictionary = std::make_shared<input::lexicon::StaticDictionary>(
                config.dictionary_resource_provider);
            if (!dictionary->open(resource_id)) {
                return base::kEngineError;
            }
            dictionaries.push_back(std::move(dictionary));
        }
        if (dictionaries.size() == 1) {
            dictionary_ = dictionaries.front();
        } else {
            dictionary_ = std::make_shared<input::lexicon::CompositeDictionary>(
                std::move(dictionaries));
        }
    } else if (config.dict_path.empty()) {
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

    if (!config.language_model_resource.empty()) {
        if (!config.dictionary_resource_provider) {
            dictionary_.reset();
            analyzer_resources_.reset();
            return base::kInvalidParam;
        }
        auto manager = std::make_unique<input::language::LanguageModelManager>(
            config.dictionary_resource_provider);
        if (!manager->Load(config.language_model_resource)) {
            dictionary_.reset();
            analyzer_resources_.reset();
            return base::kEngineError;
        }
        language_model_manager_ = std::move(manager);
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
    language_model_manager_.reset();
    initialized_ = false;
}

ai::IAiEnhancer* Engine::GetAiEnhancer() const {
    return ai_enhancer_.get();
}

const input::language::ILanguageModel* Engine::GetLanguageModel() const {
    return language_model_manager_ == nullptr ? nullptr : language_model_manager_->model();
}

void Engine::SetVoiceRecognizerFactory(CreateRecognizerFunc factory) {
    voice_factory_ = factory;
}

CreateRecognizerFunc Engine::GetVoiceRecognizerFactory() const {
    return voice_factory_;
}

} // namespace nian::core

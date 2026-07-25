// nian-ime-core/src/core/engine.h


#ifndef NIAN_CORE_ENGINE_H_
#define NIAN_CORE_ENGINE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/status.h"
#include "ai/ai_enhancer_interface.h"
#include "voice/recognizer_interface.h"
#include "engine/nian_dict.h"
#include "input/analyzer/resources.h"
#include "input/lexicon/resource_provider.h"
#include "input/language/language_model_manager.h"

namespace nian::core {

using base::Status;
using voice::CreateRecognizerFunc;


struct EngineConfig {
    std::string dict_path;
    std::shared_ptr<const input::lexicon::IResourceProvider>
        dictionary_resource_provider;
    std::vector<std::string> static_dictionary_resources;
    std::string user_dict_path;
    std::string language_model_resource;
    std::string ai_config_json;
    uint32_t max_candidates = 8;
    bool enable_ai = true;
    bool enable_voice = true;
};

class Engine {
public:
    static Engine* GetInstance();


    Status Init(const EngineConfig& config);


    void Shutdown();


    ai::IAiEnhancer* GetAiEnhancer() const;

    std::shared_ptr<engine::IDict> GetDictionary() const {
        return dictionary_;
    }
    std::shared_ptr<const input::analyzer::AnalyzerResources> GetAnalyzerResources() const {
        return analyzer_resources_;
    }
    const input::language::ILanguageModel* GetLanguageModel() const;

    void SetVoiceRecognizerFactory(CreateRecognizerFunc factory);


    CreateRecognizerFunc GetVoiceRecognizerFactory() const;


    bool IsInitialized() const { return initialized_; }

private:
    Engine() = default;
    ~Engine() = default;
    Engine(const Engine&) = delete;
    Engine& operator=(const Engine&) = delete;

    bool initialized_ = false;
    std::unique_ptr<ai::IAiEnhancer> ai_enhancer_;
    CreateRecognizerFunc voice_factory_ = nullptr;
    std::shared_ptr<engine::IDict> dictionary_;
    std::shared_ptr<const input::analyzer::AnalyzerResources> analyzer_resources_;
    std::unique_ptr<input::language::LanguageModelManager> language_model_manager_;
};

} // namespace nian::core

#endif // NIAN_CORE_ENGINE_H_

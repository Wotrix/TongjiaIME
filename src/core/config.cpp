// nian-ime-core/src/core/config.cpp
#include "core/config.h"
#include "base/logger.h"

namespace nian::core {

Status Config::LoadFromJson(const char* json, size_t len) {
    NIAN_LOG_INFO("Config::LoadFromJson called");
    (void)json;
    (void)len;

    return base::kOk;
}

std::string Config::ToJson() const {

    return "{}";
}

std::string Config::GetScheme() const { return scheme_; }
void Config::SetScheme(const std::string& scheme) { scheme_ = scheme; }

bool Config::IsAiEnabled() const { return ai_enabled_; }
void Config::SetAiEnabled(bool enabled) { ai_enabled_ = enabled; }

bool Config::IsVoiceEnabled() const { return voice_enabled_; }
void Config::SetVoiceEnabled(bool enabled) { voice_enabled_ = enabled; }

uint32_t Config::GetMaxCandidates() const { return max_candidates_; }
void Config::SetMaxCandidates(uint32_t count) { max_candidates_ = count; }

std::string Config::GetAiModel() const { return ai_model_; }
void Config::SetAiModel(const std::string& model) { ai_model_ = model; }

std::string Config::GetAiEndpoint() const { return ai_endpoint_; }
void Config::SetAiEndpoint(const std::string& endpoint) { ai_endpoint_ = endpoint; }

} // namespace nian::core

// nian-ime-core/src/core/config.h




#ifndef NIAN_CORE_CONFIG_H_
#define NIAN_CORE_CONFIG_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::core {

    using base::Status;

class Config {
public:

    Status LoadFromJson(const char* json, size_t len);


    std::string ToJson() const;




    std::string GetScheme() const;
    void SetScheme(const std::string& scheme);


    bool IsAiEnabled() const;
    void SetAiEnabled(bool enabled);


    bool IsVoiceEnabled() const;
    void SetVoiceEnabled(bool enabled);


    uint32_t GetMaxCandidates() const;
    void SetMaxCandidates(uint32_t count);


    std::string GetAiModel() const;
    void SetAiModel(const std::string& model);

    // AI API endpoint
    std::string GetAiEndpoint() const;
    void SetAiEndpoint(const std::string& endpoint);

private:

    std::string scheme_ = "quanpin";
    bool ai_enabled_ = true;
    bool voice_enabled_ = true;
    uint32_t max_candidates_ = 8;
    std::string ai_model_ = "default";
    std::string ai_endpoint_ = "";
};

} // namespace nian::core

#endif // NIAN_CORE_CONFIG_H_

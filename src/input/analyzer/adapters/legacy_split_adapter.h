#ifndef NIAN_INPUT_ANALYZER_ADAPTERS_LEGACY_SPLIT_ADAPTER_H_
#define NIAN_INPUT_ANALYZER_ADAPTERS_LEGACY_SPLIT_ADAPTER_H_

#include "engine/nian_split.h"

#include <string_view>
#include <vector>

namespace nian::input::analyzer {

class LegacySplitAdapter {
public:
    const std::vector<std::string>& syllables() const;
    bool is_complete(std::string_view text) const;
    bool is_prefix(std::string_view text) const;
    std::vector<std::string> best_path(std::string_view text, bool intact_only = true) const;
    std::vector<nian::engine::Segments> explicit_segments(std::string_view text) const;
};

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_ADAPTERS_LEGACY_SPLIT_ADAPTER_H_

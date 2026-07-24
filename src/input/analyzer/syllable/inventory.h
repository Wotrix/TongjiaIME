#ifndef NIAN_INPUT_ANALYZER_SYLLABLE_INVENTORY_H_
#define NIAN_INPUT_ANALYZER_SYLLABLE_INVENTORY_H_

#include "input/analyzer/types.h"

#include <cstddef>
#include <optional>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace nian::input::analyzer {

class LegacySplitAdapter;

class SyllableInventory {
public:
    explicit SyllableInventory(const LegacySplitAdapter& legacy_split);

    std::optional<SyllableId> Find(std::string_view text) const;
    std::string_view Resolve(SyllableId id) const;
    bool IsPrefix(std::string_view text) const;
    size_t size() const;

private:
    const std::vector<std::string>* syllables_ = nullptr;
    std::unordered_map<std::string_view, SyllableId> ids_;
};

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_SYLLABLE_INVENTORY_H_

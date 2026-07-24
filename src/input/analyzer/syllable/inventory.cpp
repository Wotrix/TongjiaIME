#include "input/analyzer/syllable/inventory.h"

#include "input/analyzer/adapters/legacy_split_adapter.h"

#include <limits>

namespace nian::input::analyzer {

SyllableInventory::SyllableInventory(const LegacySplitAdapter& legacy_split)
    : syllables_(&legacy_split.syllables()) {
    ids_.reserve(syllables_->size());
    for (size_t index = 0; index < syllables_->size(); ++index) {
        const std::string_view syllable((*syllables_)[index]);
        ids_.emplace(syllable, static_cast<SyllableId>(index));
    }
}

std::optional<SyllableId> SyllableInventory::Find(std::string_view text) const {
    const auto found = ids_.find(text);
    if (found == ids_.end()) {
        return std::nullopt;
    }
    return found->second;
}

std::string_view SyllableInventory::Resolve(SyllableId id) const {
    if (syllables_ == nullptr || id == kInvalidSyllableId || id >= syllables_->size()) {
        return {};
    }
    return (*syllables_)[id];
}

bool SyllableInventory::IsPrefix(std::string_view text) const {
    if (text.empty()) {
        return false;
    }
    for (const std::string& syllable : *syllables_) {
        if (syllable.size() >= text.size() &&
            std::string_view(syllable).substr(0, text.size()) == text) {
            return true;
        }
    }
    return false;
}

size_t SyllableInventory::size() const {
    return syllables_ == nullptr ? 0 : syllables_->size();
}

} // namespace nian::input::analyzer

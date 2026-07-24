// nian-ime-core/src/engine/nian_dict_embedded.cpp
// Embedded dictionary implementation

#include "engine/nian_dict_embedded.h"
#include <algorithm>

// Include the generated data
#include "engine/nian_dict_data.inc"

namespace nian::engine {

NianDictEmbedded::NianDictEmbedded() {
    // Build hash map from compile-time data
    const size_t num_entries = sizeof(dict_data::k_dict_data) / sizeof(dict_data::k_dict_data[0]);
    for (size_t i = 0; i < num_entries; ++i) {
        const char* pinyin = dict_data::k_dict_data[i].first;
        const dict_data::DictEntryView* entries = dict_data::k_dict_data[i].second;
        uint32_t count = dict_data::k_dict_counts[i];

        std::vector<DictEntry> entry_list;
        entry_list.reserve(count);
        for (uint32_t j = 0; j < count; ++j) {
            entry_list.emplace_back(entries[j].word, pinyin, entries[j].frequency);
        }
        data_[pinyin] = std::move(entry_list);
    }
    opened_ = true;
}

bool NianDictEmbedded::open(const std::string& path) {
    // Embedded dict doesn't need a file, but we respect the interface
    (void)path;
    opened_ = true;
    return true;
}

void NianDictEmbedded::close() {
    data_.clear();
    opened_ = false;
}

bool NianDictEmbedded::is_open() const {
    return opened_;
}

DictResult NianDictEmbedded::search_exact(const std::string& pinyin) const {
    DictResult result;
    result.exact_match = true;

    auto it = data_.find(pinyin);
    if (it != data_.end()) {
        result.entries = it->second;
    }

    return result;
}

DictResult NianDictEmbedded::search_prefix(const std::string& pinyin, uint32_t limit) const {
    DictResult result;
    result.exact_match = false;

    for (const auto& pair : data_) {
        const std::string& key = pair.first;
        if (key.size() >= pinyin.size() && key.compare(0, pinyin.size(), pinyin) == 0) {
            for (const auto& entry : pair.second) {
                result.entries.push_back(entry);
            }
        }
    }

    // Sort by frequency (descending)
    std::sort(result.entries.begin(), result.entries.end(),
        [](const DictEntry& a, const DictEntry& b) {
            return a.frequency > b.frequency;
        });

    // Apply limit
    if (static_cast<uint32_t>(result.entries.size()) > limit) {
        result.entries.resize(limit);
    }

    return result;
}

DictResult NianDictEmbedded::search_jianpin(const std::string& jianpin, uint32_t limit) const {
    // Simplified: scan all entries and check if pinyin initials match
    DictResult result;
    result.exact_match = false;

    for (const auto& pair : data_) {
        const std::string& pinyin = pair.first;
        // Extract initials (jianpin) from pinyin
        std::string initials;
        for (char c : pinyin) {
            if (c != '\'') {
                initials.push_back(c);
            }
        }

        if (initials == jianpin) {
            for (const auto& entry : pair.second) {
                result.entries.push_back(entry);
            }
        }
    }

    // Sort by frequency (descending)
    std::sort(result.entries.begin(), result.entries.end(),
        [](const DictEntry& a, const DictEntry& b) {
            return a.frequency > b.frequency;
        });

    // Apply limit
    if (static_cast<uint32_t>(result.entries.size()) > limit) {
        result.entries.resize(limit);
    }

    return result;
}

// Factory function
IDict* CreateDictEmbedded() {
    return new NianDictEmbedded();
}

} // namespace nian::engine

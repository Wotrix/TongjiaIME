#include "input/lexicon/composite_dictionary.h"

#include <algorithm>
#include <map>
#include <tuple>
#include <utility>

namespace nian::input::lexicon {
namespace {

bool EntryPriority(const engine::DictEntry& lhs, const engine::DictEntry& rhs) {
    if (lhs.frequency != rhs.frequency) {
        return lhs.frequency > rhs.frequency;
    }
    if (lhs.word != rhs.word) {
        return lhs.word < rhs.word;
    }
    return lhs.pinyin < rhs.pinyin;
}

} // namespace

CompositeDictionary::CompositeDictionary(
    std::vector<std::shared_ptr<engine::IDict>> dictionaries)
    : dictionaries_(std::move(dictionaries)) {}

bool CompositeDictionary::open(const std::string& resource_id) {
    if (resource_id.empty()) {
        return is_open();
    }
    bool opened = !dictionaries_.empty();
    for (const auto& dictionary : dictionaries_) {
        opened = dictionary != nullptr && dictionary->open(resource_id) && opened;
    }
    return opened;
}

void CompositeDictionary::close() {
    for (const auto& dictionary : dictionaries_) {
        if (dictionary != nullptr) {
            dictionary->close();
        }
    }
}

bool CompositeDictionary::is_open() const {
    return !dictionaries_.empty() && std::all_of(
        dictionaries_.begin(), dictionaries_.end(),
        [](const std::shared_ptr<engine::IDict>& dictionary) {
            return dictionary != nullptr && dictionary->is_open();
        });
}

engine::DictResult CompositeDictionary::Merge(
    const std::vector<engine::DictResult>& results,
    bool exact_match,
    uint32_t limit) const {
    engine::DictResult merged;
    merged.exact_match = exact_match;
    std::map<std::pair<std::string, std::string>, engine::DictEntry> unique;
    for (const engine::DictResult& result : results) {
        for (const engine::DictEntry& entry : result.entries) {
            const auto key = std::make_pair(entry.word, entry.pinyin);
            const auto existing = unique.find(key);
            if (existing == unique.end() || entry.frequency > existing->second.frequency || entry.flags > existing->second.flags) {
                unique[key] = entry;
            }
        }
    }
    for (auto& item : unique) {
        merged.entries.push_back(std::move(item.second));
    }
    std::sort(merged.entries.begin(), merged.entries.end(), EntryPriority);
    if (merged.entries.size() > limit) {
        merged.entries.resize(limit);
    }
    return merged;
}

engine::DictResult CompositeDictionary::search_exact(const std::string& pinyin) const {
    std::vector<engine::DictResult> results;
    results.reserve(dictionaries_.size());
    for (const auto& dictionary : dictionaries_) {
        if (dictionary != nullptr && dictionary->is_open()) {
            results.push_back(dictionary->search_exact(pinyin));
        }
    }
    return Merge(results, true, UINT32_MAX);
}

engine::DictResult CompositeDictionary::search_prefix(
    const std::string& pinyin,
    uint32_t limit) const {
    std::vector<engine::DictResult> results;
    results.reserve(dictionaries_.size());
    for (const auto& dictionary : dictionaries_) {
        if (dictionary != nullptr && dictionary->is_open()) {
            results.push_back(dictionary->search_prefix(pinyin, limit));
        }
    }
    return Merge(results, false, limit);
}

bool CompositeDictionary::has_prefix(const std::string& pinyin) const {
    return std::any_of(
        dictionaries_.begin(), dictionaries_.end(),
        [&pinyin](const std::shared_ptr<engine::IDict>& dictionary) {
            return dictionary != nullptr && dictionary->is_open() &&
                   dictionary->has_prefix(pinyin);
        });
}


engine::DictResult CompositeDictionary::search_ninekey(
    const std::string& digits, uint32_t limit) const {
    engine::DictResult result;
    for (const auto& dict : dictionaries_) {
        if (dict == nullptr || !dict->is_open()) continue;
        engine::DictResult sub = dict->search_ninekey(digits, limit);
        result.entries.insert(result.entries.end(), sub.entries.begin(), sub.entries.end());
    }
    return result;
}

engine::DictResult CompositeDictionary::search_jianpin(
    const std::string& jianpin,
    uint32_t limit) const {
    std::vector<engine::DictResult> results;
    results.reserve(dictionaries_.size());
    for (const auto& dictionary : dictionaries_) {
        if (dictionary != nullptr && dictionary->is_open()) {
            results.push_back(dictionary->search_jianpin(jianpin, limit));
        }
    }
    return Merge(results, false, limit);
}

} // namespace nian::input::lexicon

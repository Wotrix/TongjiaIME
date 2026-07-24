// nian-ime-core/src/engine/nian_dict_memory.cpp
// Memory-based dictionary (for testing)

#include "engine/nian_dict.h"
#include <algorithm>
#include <unordered_map>

namespace nian::engine {

class MemoryDict : public IDict {
public:
    MemoryDict() = default;

    bool open(const std::string& path) override {
        // Memory dict doesn't need a file
        (void)path;
        return true;
    }

    void close() override {
        entries_.clear();
    }

    bool is_open() const override { return true; }

    // Add entry (for testing)
    void add_entry(const std::string& word, const std::string& pinyin, uint32_t freq) {
        entries_.emplace_back(word, pinyin, freq);
    }

    DictResult search_exact(const std::string& pinyin) const override {
        DictResult result;
        result.exact_match = true;

        for (const auto& entry : entries_) {
            if (entry.pinyin == pinyin) {
                result.entries.push_back(entry);
            }
        }

        // Sort by frequency (descending)
        std::sort(result.entries.begin(), result.entries.end(),
            [](const DictEntry& a, const DictEntry& b) {
                return a.frequency > b.frequency;
            });

        return result;
    }

    DictResult search_prefix(const std::string& pinyin, uint32_t limit) const override {
        DictResult result;
        result.exact_match = false;

        for (const auto& entry : entries_) {
            if (entry.pinyin.size() >= pinyin.size() &&
                entry.pinyin.compare(0, pinyin.size(), pinyin) == 0) {
                result.entries.push_back(entry);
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

    DictResult search_jianpin(const std::string& jianpin, uint32_t limit) const override {
        // Simplified: memory dict doesn't support jianpin efficiently
        (void)jianpin;
        (void)limit;
        return DictResult{};
    }

private:
    std::vector<DictEntry> entries_;
};

IDict* CreateMemoryDict() {
    auto* dict = new MemoryDict();
    // Add some default entries for testing
    dict->add_entry("你好", "nihao", 1000);
    dict->add_entry("尼浩", "nihao", 50);
    dict->add_entry("霓虹", "nihong", 800);
    dict->add_entry("你", "ni", 2000);
    dict->add_entry("泥", "ni", 500);
    dict->add_entry("你好吗", "nihaoma", 600);
    dict->add_entry("您好", "ninhao", 700);
    return dict;
}

void DestroyDict(IDict* dict) {
    delete dict;
}

} // namespace nian::engine

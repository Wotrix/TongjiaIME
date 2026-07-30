// nian-ime-core/src/engine/nian_dict.h
// Dictionary interface for NianIME
// Pure C++17, zero platform dependency

#ifndef NIAN_ENGINE_NIAN_DICT_H_
#define NIAN_ENGINE_NIAN_DICT_H_

#include <cstdint>
#include <string>
#include <vector>

namespace nian::engine {

// A single dictionary entry
struct DictEntry {
    std::string word;       // Chinese word/phrase
    std::string pinyin;     // Full pinyin (e.g., "nihao")
    uint32_t frequency;     // Word frequency (higher = more common)
    uint32_t flags = 0;     // Category: 0=common 1=tech 2=brand 3=place 4=internet

    DictEntry() = default;
    DictEntry(std::string w, std::string p, uint32_t freq)
        : word(std::move(w)), pinyin(std::move(p)), frequency(freq) {}
    DictEntry(std::string w, std::string p, uint32_t freq, uint32_t flg)
        : word(std::move(w)), pinyin(std::move(p)), frequency(freq), flags(flg) {}
};

// Search result
struct DictResult {
    std::vector<DictEntry> entries;
    bool exact_match = false;   // true: exact pinyin match, false: prefix match
};

// Dictionary interface
class IDict {
public:
    virtual ~IDict() = default;

    // Open dictionary (file path or resource)
    virtual bool open(const std::string& path) = 0;

    // Close dictionary
    virtual void close() = 0;

    // Is dictionary ready
    virtual bool is_open() const = 0;

    // Search by exact pinyin
    // e.g., "nihao" -> [{"你好", 1000}, {"尼浩", 50}]
    virtual DictResult search_exact(const std::string& pinyin) const = 0;

    // Search by prefix (for auto-complete)
    // e.g., "ni" -> [{"你好", 1000}, {"霓虹", 800}, ...]
    virtual DictResult search_prefix(const std::string& pinyin, uint32_t limit = 10) const = 0;

    // Fast path for candidate generation. Implementations backed by compact
    // prefix indexes should override this to avoid materializing candidates.
    virtual bool has_prefix(const std::string& pinyin) const {
        return !search_prefix(pinyin, 1).entries.empty();
    }

    // Search by jianpin (first letter of each syllable)
    // e.g., "nh" -> [{"你好", 1000}, ...]
    virtual DictResult search_jianpin(const std::string& jianpin, uint32_t limit = 10) const = 0;

    virtual DictResult search_ninekey(const std::string& digits, uint32_t limit = 10) const {
        (void)digits;
        (void)limit;
        return {};
    }
};

// Create a memory-based dictionary (for testing)
IDict* CreateMemoryDict();

IDict* CreateSqliteDict();

// Destroy dictionary
void DestroyDict(IDict* dict);

} // namespace nian::engine

#endif // NIAN_ENGINE_NIAN_DICT_H_

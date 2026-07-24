// nian-ime-core/src/engine/nian_dict_embedded.h
// Embedded dictionary: data compiled into binary, zero runtime dependency

#ifndef NIAN_ENGINE_NIAN_DICT_EMBEDDED_H_
#define NIAN_ENGINE_NIAN_DICT_EMBEDDED_H_

#include "engine/nian_dict.h"
#include <string>
#include <unordered_map>
#include <vector>

namespace nian::engine {

class NianDictEmbedded : public IDict {
public:
    NianDictEmbedded();

    bool open(const std::string& path) override;
    void close() override;
    bool is_open() const override;

    DictResult search_exact(const std::string& pinyin) const override;
    DictResult search_prefix(const std::string& pinyin, uint32_t limit = 10) const override;
    DictResult search_jianpin(const std::string& jianpin, uint32_t limit = 10) const override;

private:
    // Hash map: pinyin -> sorted list of (word, frequency)
    std::unordered_map<std::string, std::vector<DictEntry>> data_;
    bool opened_ = false;
};

// Factory function
IDict* CreateDictEmbedded();

} // namespace nian::engine

#endif // NIAN_ENGINE_NIAN_DICT_EMBEDDED_H_

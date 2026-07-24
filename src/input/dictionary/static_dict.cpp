// nian-ime-core/src/input/dictionary/static_dict.cpp
#include "input/dictionary/interface.h"
#include <algorithm>

namespace nian::input {

class StaticDict : public IDictionary {
public:
    Status Load(const char* path, size_t path_len) override {

    (void)path;
    (void)path_len;
        return base::kOk;
    }

    Status Lookup(std::string_view pinyin, std::vector<DictEntry>& out, size_t max_results) override {

    (void)pinyin;
    (void)out;
    (void)max_results;
        return base::kOk;
    }

    Status LookupExact(std::string_view pinyin, std::vector<DictEntry>& out) override {
    (void)pinyin;
    (void)out;
        return base::kOk;
    }

    Status UpdateFrequency(std::string_view word, uint32_t delta) override {
    (void)word;
    (void)delta;
        return base::kOk;
    }
};

IDictionary* CreateStaticDict() { return new StaticDict(); }
void DestroyDict(IDictionary* dict) { delete dict; }

} // namespace nian::input

// nian-ime-core/src/input/dictionary/interface.h





#ifndef NIAN_INPUT_DICTIONARY_INTERFACE_H_
#define NIAN_INPUT_DICTIONARY_INTERFACE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::input {

    using base::Status;


struct DictEntry {
    std::string word;
    uint32_t frequency;
};


class IDictionary {
public:
    virtual ~IDictionary() = default;


    virtual Status Load(const char* path, size_t path_len) = 0;


    virtual Status Lookup(
        std::string_view pinyin,
        std::vector<DictEntry>& out_entries,
        size_t max_results = 10
    ) = 0;


    virtual Status LookupExact(
        std::string_view pinyin,
        std::vector<DictEntry>& out_entries
    ) = 0;


    virtual Status UpdateFrequency(std::string_view word, uint32_t delta) = 0;
};

IDictionary* CreateStaticDict();
void DestroyStaticDict(IDictionary* dictionary);

} // namespace nian::input

#endif // NIAN_INPUT_DICTIONARY_INTERFACE_H_

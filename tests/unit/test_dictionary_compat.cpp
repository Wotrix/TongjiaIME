#include "input/dictionary/interface.h"

#include <cassert>
#include <cstdio>
#include <string>
#include <vector>

void test_legacy_static_dictionary_adapter() {
    nian::input::IDictionary* dictionary = nian::input::CreateStaticDict();
    assert(dictionary != nullptr);
    assert(dictionary->Load(nullptr, 1) == nian::base::kInvalidParam);
    const std::string path = std::string(NIAN_TEST_DATA_DIR) + "/seed.dict";
    assert(dictionary->Load(path.data(), path.size()) == nian::base::kOk);

    std::vector<nian::input::DictEntry> entries;
    assert(dictionary->LookupExact("nihao", entries) == nian::base::kOk);
    assert(!entries.empty());
    assert(entries.front().word == "你好");

    nian::input::DestroyStaticDict(dictionary);
    std::printf("[  OK  ] legacy_static_dictionary_adapter\n");
}

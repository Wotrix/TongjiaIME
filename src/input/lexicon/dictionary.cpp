// nian-ime-core/src/input/lexicon/dictionary.cpp
#include "input/lexicon/dictionary.h"
#include "input/lexicon/loader.h"

#include <algorithm>
#include <utility>

namespace nian::input::lexicon {

static engine::DictEntry to_engine_entry(const WordEntry& we) {
    return engine::DictEntry(we.word, we.full_pinyin(), we.frequency);
}

bool LexiconDict::open(const std::string& path) {
    if (path.empty()) {
        opened_ = true;
        return true;
    }

    const LoadResult loaded = load_text_dict(path);
    if (loaded.entries.empty() && !loaded.errors.empty()) {
        opened_ = false;
        return false;
    }

    LexTrie loaded_trie;
    for (const WordEntry& entry : loaded.entries) {
        loaded_trie.insert(entry);
    }
    trie_ = std::move(loaded_trie);
    opened_ = true;
    return true;
}

void LexiconDict::close() {
    trie_ = LexTrie{};
    opened_ = false;
}

bool LexiconDict::is_open() const {
    return opened_;
}

engine::DictResult LexiconDict::search_exact(const std::string& pinyin) const {
    engine::DictResult result;
    result.exact_match = true;
    auto entries = trie_.search_exact(pinyin);
    for (const auto& we : entries) {
        result.entries.push_back(to_engine_entry(we));
    }
    return result;
}

engine::DictResult LexiconDict::search_prefix(const std::string& pinyin, uint32_t limit) const {
    engine::DictResult result;
    result.exact_match = false;
    auto entries = trie_.search_prefix(pinyin, limit);
    for (const auto& we : entries) {
        result.entries.push_back(to_engine_entry(we));
    }
    return result;
}

engine::DictResult LexiconDict::search_jianpin(const std::string& jianpin, uint32_t limit) const {
    engine::DictResult result;
    result.exact_match = false;
    auto entries = trie_.search_prefix(jianpin, limit);
    for (const auto& we : entries) {
        result.entries.push_back(to_engine_entry(we));
    }
    return result;
}

engine::IDict* CreateLexiconDict() {
    return new LexiconDict();
}

} // namespace nian::input::lexicon

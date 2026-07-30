// nian-ime-core/src/input/lexicon/dictionary.h
// Trie-based lexicon dictionary implementing engine::IDict

#ifndef NIAN_INPUT_LEXICON_DICTIONARY_H_
#define NIAN_INPUT_LEXICON_DICTIONARY_H_

#include "engine/nian_dict.h"
#include "input/lexicon/trie.h"
#include <string>

namespace nian::input::lexicon {

// Trie-based dictionary implementation
// Provides O(L) exact lookup and O(L+N) prefix search
// where L = pinyin length, N = subtree size
class LexiconDict : public engine::IDict {
public:
    LexiconDict() = default;

    // IDict interface
    bool open(const std::string& path) override;
    void close() override;
    bool is_open() const override;

    engine::DictResult search_exact(const std::string& pinyin) const override;
    engine::DictResult search_prefix(const std::string& pinyin, uint32_t limit = 10) const override;
    engine::DictResult search_jianpin(const std::string& jianpin, uint32_t limit = 10) const override;
    engine::DictResult search_ninekey(const std::string& digits, uint32_t limit = 10) const override;

    // Direct trie access for building
    LexTrie& trie() { return trie_; }
    const LexTrie& trie() const { return trie_; }

private:
    LexTrie trie_;
    bool opened_ = false;
};

// Factory function
engine::IDict* CreateLexiconDict();

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_DICTIONARY_H_

// nian-ime-core/src/input/lexicon/trie.h
// Trie for pinyin-to-word lookup in the lexicon

#ifndef NIAN_INPUT_LEXICON_TRIE_H_
#define NIAN_INPUT_LEXICON_TRIE_H_

#include "input/lexicon/word_entry.h"
#include <cstdint>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace nian::input::lexicon {

// Trie node for lexicon lookup
// Key: concatenated pinyin (e.g., "nihao")
// Value: word entries at this node
struct LexTrieNode {
    std::unordered_map<char, LexTrieNode> children;
    std::vector<WordEntry> entries;  // Words that end at this node
    bool is_end = false;             // At least one word ends here
};

// Trie for fast pinyin-to-word prefix and exact matching
class LexTrie {
public:
    LexTrie() = default;

    // Insert a word entry into the trie
    // Uses full_pinyin() as the key
    void insert(const WordEntry& entry);

    // Exact match: find all words with exact pinyin
    // Returns sorted by frequency (descending)
    std::vector<WordEntry> search_exact(std::string_view pinyin) const;

    // Prefix match: find all words whose pinyin starts with given prefix
    // limit: max results
    // Returns sorted by frequency (descending)
    std::vector<WordEntry> search_prefix(std::string_view pinyin, uint32_t limit = 10) const;

    // Number of entries stored
    size_t entry_count() const { return entry_count_; }

    // Number of nodes in the trie
    size_t node_count() const { return node_count_; }

    const LexTrieNode& root() const { return root_; }

private:
    LexTrieNode root_;
    size_t entry_count_ = 0;
    size_t node_count_ = 1;  // root counts as 1

    // Collect all entries from a subtree (for prefix search)
    void collect_entries(const LexTrieNode& node,
                         std::vector<WordEntry>& results,
                         uint32_t limit) const;
};

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_TRIE_H_

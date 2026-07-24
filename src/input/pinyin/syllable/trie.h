// nian-ime-core/src/input/pinyin/syllable/trie.h
// Trie for efficient pinyin syllable prefix matching

#ifndef NIAN_INPUT_PINYIN_SYLLABLE_TRIE_H_
#define NIAN_INPUT_PINYIN_SYLLABLE_TRIE_H_

#include <cstddef>
#include <string>
#include <unordered_map>
#include <vector>

namespace nian::input::pinyin {

// Trie node for syllable lookup
struct TrieNode {
    std::unordered_map<char, TrieNode> children;
    bool is_end = false;  // Complete syllable ends here
    bool is_prefix = false;  // Valid prefix for longer syllables
};

// Trie for pinyin syllable matching
// Supports: insert, contains, match_prefix
class SyllableTrie {
public:
    SyllableTrie();

    // Insert a syllable (e.g., "nihao")
    void insert(const std::string& syllable);

    // Check if string is a complete syllable
    bool contains(const std::string& syllable) const;

    // Check if string is a valid prefix of any syllable
    bool is_prefix(const std::string& str) const;

    // Check if string is either complete or prefix
    bool is_complete_or_prefix(const std::string& str) const;

    // Find all syllables that start with given prefix
    // Returns list of (syllable, is_complete) pairs
    std::vector<std::pair<std::string, bool>> find_with_prefix(
        const std::string& prefix, size_t max_results = 10) const;

    // Get total number of syllables
    size_t size() const { return size_; }

private:
    TrieNode root_;
    size_t size_ = 0;

    // Helper: collect all syllables from a node
    void collect(const TrieNode& node, std::string& current,
                 std::vector<std::pair<std::string, bool>>& results,
                 size_t max_results) const;
};

} // namespace nian::input::pinyin

#endif // NIAN_INPUT_PINYIN_SYLLABLE_TRIE_H_

// nian-ime-core/src/input/pinyin/syllable/trie.cpp
// Trie implementation

#include "input/pinyin/syllable/trie.h"
#include "engine/nian_split.h"

namespace nian::input::pinyin {

SyllableTrie::SyllableTrie() {
    // Initialize with all 417 syllables from nian_split
    for (const auto& syllable : engine::intact_pinyin_list()) {
        insert(syllable);
    }
}

void SyllableTrie::insert(const std::string& syllable) {
    TrieNode* node = &root_;
    for (char c : syllable) {
        node = &node->children[c];
        node->is_prefix = true;
    }
    node->is_end = true;
    ++size_;
}

bool SyllableTrie::contains(const std::string& syllable) const {
    const TrieNode* node = &root_;
    for (char c : syllable) {
        auto it = node->children.find(c);
        if (it == node->children.end()) return false;
        node = &it->second;
    }
    return node->is_end;
}

bool SyllableTrie::is_prefix(const std::string& str) const {
    const TrieNode* node = &root_;
    for (char c : str) {
        auto it = node->children.find(c);
        if (it == node->children.end()) return false;
        node = &it->second;
    }
    return node->is_prefix;
}

bool SyllableTrie::is_complete_or_prefix(const std::string& str) const {
    const TrieNode* node = &root_;
    for (char c : str) {
        auto it = node->children.find(c);
        if (it == node->children.end()) return false;
        node = &it->second;
    }
    return node->is_end || node->is_prefix;
}

std::vector<std::pair<std::string, bool>> SyllableTrie::find_with_prefix(
    const std::string& prefix, size_t max_results) const {

    // Navigate to prefix node
    const TrieNode* node = &root_;
    for (char c : prefix) {
        auto it = node->children.find(c);
        if (it == node->children.end()) return {};
        node = &it->second;
    }

    // Collect all syllables from this node
    std::vector<std::pair<std::string, bool>> results;
    std::string current = prefix;
    collect(*node, current, results, max_results);
    return results;
}

void SyllableTrie::collect(const TrieNode& node, std::string& current,
                           std::vector<std::pair<std::string, bool>>& results,
                           size_t max_results) const {
    if (results.size() >= max_results) return;

    if (node.is_end) {
        results.emplace_back(current, true);
    }

    for (const auto& [ch, child] : node.children) {
        if (results.size() >= max_results) break;
        current.push_back(ch);
        collect(child, current, results, max_results);
        current.pop_back();
    }
}

} // namespace nian::input::pinyin

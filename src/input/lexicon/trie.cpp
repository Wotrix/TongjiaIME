// nian-ime-core/src/input/lexicon/trie.cpp
// Trie implementation for pinyin-to-word lookup

#include "input/lexicon/trie.h"
#include <algorithm>

namespace nian::input::lexicon {

void LexTrie::insert(const WordEntry& entry) {
    std::string key = entry.full_pinyin();
    if (key.empty()) return;

    LexTrieNode* node = &root_;
    for (char c : key) {
        node = &node->children[c];
        ++node_count_;
    }
    node->is_end = true;
    node->entries.push_back(entry);

    // Keep entries sorted by frequency (descending) at each node
    std::sort(node->entries.begin(), node->entries.end(),
        [](const WordEntry& a, const WordEntry& b) {
            return a.frequency > b.frequency;
        });

    ++entry_count_;
}

std::vector<WordEntry> LexTrie::search_exact(std::string_view pinyin) const {
    const LexTrieNode* node = &root_;
    for (char c : pinyin) {
        auto it = node->children.find(c);
        if (it == node->children.end()) return {};
        node = &it->second;
    }

    if (node->is_end) {
        return node->entries;
    }
    return {};
}

std::vector<WordEntry> LexTrie::search_prefix(std::string_view pinyin, uint32_t limit) const {
    const LexTrieNode* node = &root_;
    for (char c : pinyin) {
        auto it = node->children.find(c);
        if (it == node->children.end()) return {};
        node = &it->second;
    }

    // Collect all entries from this subtree
    std::vector<WordEntry> results;

    // First, add entries at the exact match node
    if (node->is_end) {
        for (const auto& entry : node->entries) {
            results.push_back(entry);
            if (results.size() >= static_cast<size_t>(limit)) {
                return results;
            }
        }
    }

    // Then collect from children
    collect_entries(*node, results, limit);

    return results;
}

void LexTrie::collect_entries(const LexTrieNode& node,
                               std::vector<WordEntry>& results,
                               uint32_t limit) const {
    if (results.size() >= static_cast<size_t>(limit)) return;

    for (const auto& [ch, child] : node.children) {
        if (child.is_end) {
            for (const auto& entry : child.entries) {
                results.push_back(entry);
                if (results.size() >= static_cast<size_t>(limit)) return;
            }
        }
        collect_entries(child, results, limit);
        if (results.size() >= static_cast<size_t>(limit)) return;
    }
}

} // namespace nian::input::lexicon

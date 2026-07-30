// nian-ime-core/src/input/lexicon/dictionary.cpp
#include "input/lexicon/dictionary.h"
#include "input/lexicon/loader.h"

#include <algorithm>
#include <functional>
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

engine::DictResult LexiconDict::search_ninekey(const std::string& digits, uint32_t limit) const {
    engine::DictResult result;
    if (limit == 0 || digits.empty() || !opened_) return result;

    static const char* kT9Map[10] = {"", "", "abc", "def", "ghi", "jkl", "mno", "pqrs", "tuv", "wxyz"};
    for (char ch : digits) {
        if (ch < '0' || ch > '9') return result;
    }

    std::vector<engine::DictEntry> all;
    std::function<void(const LexTrieNode&, size_t)> dfs;
    int dlen = static_cast<int>(digits.size());
    dfs = [&](const LexTrieNode& node, size_t pos) {
        if (pos == static_cast<size_t>(dlen)) {
            if (node.is_end) {
                for (const auto& we : node.entries) {
                    all.emplace_back(we.word, we.full_pinyin(), we.frequency);
                }
            }
            return;
        }
        int idx = digits[pos] - '0';
        if (idx < 2 || idx > 9) return;
        for (const char* ch = kT9Map[idx]; *ch; ++ch) {
            auto it = node.children.find(*ch);
            if (it != node.children.end()) {
                dfs(it->second, pos + 1);
            }
        }
    };
    dfs(trie_.root(), 0);

    std::sort(all.begin(), all.end(),
        [](const engine::DictEntry& a, const engine::DictEntry& b) {
            return a.frequency > b.frequency;
        });
    if (all.size() > static_cast<size_t>(limit)) all.resize(limit);
    result.entries = std::move(all);
    return result;
}


engine::IDict* CreateLexiconDict() {
    return new LexiconDict();
}

} // namespace nian::input::lexicon

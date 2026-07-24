// nian-ime-core/src/input/dictionary/static_dict.cpp
#include "input/dictionary/interface.h"

#include "engine/nian_dict.h"
#include "input/lexicon/dictionary.h"

#include <cstdint>
#include <limits>
#include <memory>
#include <string>
#include <utility>

namespace nian::input {

class StaticDictAdapter final : public IDictionary {
public:
    Status Load(const char* path, size_t path_len) override {
        if (path == nullptr && path_len != 0) {
            return base::kInvalidParam;
        }

        const std::string dictionary_path = path == nullptr
            ? std::string{}
            : std::string(path, path_len);
        auto dictionary = std::make_unique<lexicon::LexiconDict>();
        if (!dictionary->open(dictionary_path)) {
            return base::kEngineError;
        }
        dictionary_ = std::move(dictionary);
        return base::kOk;
    }

    Status Lookup(std::string_view pinyin, std::vector<DictEntry>& out, size_t max_results) override {
        if (!dictionary_) {
            return base::kEngineError;
        }

        const uint32_t limit = max_results > std::numeric_limits<uint32_t>::max()
            ? std::numeric_limits<uint32_t>::max()
            : static_cast<uint32_t>(max_results);
        CopyEntries(dictionary_->search_prefix(std::string(pinyin), limit), out);
        return base::kOk;
    }

    Status LookupExact(std::string_view pinyin, std::vector<DictEntry>& out) override {
        if (!dictionary_) {
            return base::kEngineError;
        }

        CopyEntries(dictionary_->search_exact(std::string(pinyin)), out);
        return base::kOk;
    }

    Status UpdateFrequency(std::string_view word, uint32_t delta) override {
        (void)word;
        (void)delta;
        return base::kEngineError;
    }

private:
    static void CopyEntries(
        const engine::DictResult& result,
        std::vector<DictEntry>& out) {
        out.clear();
        out.reserve(result.entries.size());
        for (const engine::DictEntry& entry : result.entries) {
            out.push_back(DictEntry{entry.word, entry.frequency});
        }
    }

    std::unique_ptr<engine::IDict> dictionary_;
};

IDictionary* CreateStaticDict() { return new StaticDictAdapter(); }
void DestroyStaticDict(IDictionary* dictionary) { delete dictionary; }

} // namespace nian::input

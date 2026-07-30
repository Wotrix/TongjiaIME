#ifndef NIAN_INPUT_LEXICON_STATIC_DICTIONARY_H_
#define NIAN_INPUT_LEXICON_STATIC_DICTIONARY_H_

#include "engine/nian_dict.h"
#include "input/lexicon/ndict_loader.h"
#include "input/lexicon/resource_provider.h"

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace nian::input::lexicon {

class StaticDictionary final : public engine::IDict {
public:
    explicit StaticDictionary(std::shared_ptr<const IResourceProvider> provider);

    bool open(const std::string& resource_id) override;
    void close() override;
    bool is_open() const override;
    engine::DictResult search_exact(const std::string& pinyin) const override;
    engine::DictResult search_prefix(
        const std::string& pinyin,
        uint32_t limit = 10) const override;
    bool has_prefix(const std::string& pinyin) const override;
    engine::DictResult search_jianpin(
        const std::string& jianpin,
        uint32_t limit = 10) const override;
    engine::DictResult search_ninekey(
        const std::string& digits,
        uint32_t limit = 10) const override;

private:
    static constexpr uint32_t kInvalidState = 0;

    uint32_t Walk(const std::string& pinyin) const;
    bool LoadPrefixTopK(MemoryView memory);
    bool LoadJianpinIndex(MemoryView memory);
    bool HasPrefixTopK() const;
    bool ReconstructPinyin(uint32_t state, std::string& output) const;
    void AppendPrefixTopK(
        uint32_t state,
        uint32_t limit,
        std::vector<engine::DictEntry>& output) const;
    const NdictSparseTerminalRecord* FindTerminal(uint32_t state) const;
    void AppendEntries(
        uint32_t state,
        const std::string& pinyin,
        std::vector<engine::DictEntry>& output) const;
    void CollectPrefix(
        uint32_t state,
        std::string& pinyin,
        std::vector<engine::DictEntry>& output) const;

    std::shared_ptr<const IResourceProvider> provider_;
    std::shared_ptr<const ReadOnlyResource> resource_;
    NdictView view_;
    const uint8_t* prefix_top_k_ranges_ = nullptr;
    const uint8_t* prefix_top_k_entries_ = nullptr;
    const uint8_t* entry_terminal_states_ = nullptr;
    size_t prefix_top_k_entry_count_ = 0;
    const uint8_t* jianpin_index_ = nullptr;
    const uint8_t* jianpin_blob_ = nullptr;
    size_t jianpin_index_count_ = 0;
};

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_STATIC_DICTIONARY_H_

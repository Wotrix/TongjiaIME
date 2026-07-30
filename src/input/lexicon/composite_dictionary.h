#ifndef NIAN_INPUT_LEXICON_COMPOSITE_DICTIONARY_H_
#define NIAN_INPUT_LEXICON_COMPOSITE_DICTIONARY_H_

#include "engine/nian_dict.h"

#include <memory>
#include <string>
#include <vector>

namespace nian::input::lexicon {

class CompositeDictionary final : public engine::IDict {
public:
    explicit CompositeDictionary(std::vector<std::shared_ptr<engine::IDict>> dictionaries);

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
    engine::DictResult Merge(
        const std::vector<engine::DictResult>& results,
        bool exact_match,
        uint32_t limit) const;

    std::vector<std::shared_ptr<engine::IDict>> dictionaries_;
};

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_COMPOSITE_DICTIONARY_H_

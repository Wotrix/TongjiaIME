#ifndef NIAN_INPUT_LANGUAGE_NGRAM_MODEL_H_
#define NIAN_INPUT_LANGUAGE_NGRAM_MODEL_H_

#include "input/language/language_model.h"
#include "input/language/ngram_loader.h"

#include <cstdint>
#include <string>
#include <vector>

namespace nian::input::language {

class NgramModel final : public ILanguageModel {
public:
    static constexpr float kFloorLogProbability = -20.0F;

    bool Load(lexicon::MemoryView memory);
    void Reset();
    bool is_loaded() const;
    float score(const std::vector<std::string>& words) const override;

private:
    bool FindWordId(const std::string& word, uint32_t& output) const;
    float LookupUnigram(uint32_t word_id) const;
    bool LookupBigram(uint32_t previous_word_id, uint32_t word_id, float& output) const;
    bool LookupTrigram(
        uint32_t first_word_id,
        uint32_t second_word_id,
        uint32_t word_id,
        float& output) const;

    NgramView view_;
};

} // namespace nian::input::language

#endif // NIAN_INPUT_LANGUAGE_NGRAM_MODEL_H_

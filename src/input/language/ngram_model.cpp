#include "input/language/ngram_model.h"
#include "input/language/language_model_manager.h"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <tuple>

namespace nian::input::language {
namespace {

int compare_word(const VocabularyRecord& record, const uint8_t* blob,
                 const std::string& word) {
    const size_t common = std::min<size_t>(record.word_length, word.size());
    const int comparison = std::memcmp(blob + record.word_offset, word.data(), common);
    if (comparison != 0) {
        return comparison;
    }
    return record.word_length < word.size() ? -1 :
        record.word_length > word.size() ? 1 : 0;
}

} // namespace

bool NgramModel::Load(lexicon::MemoryView memory) {
    NgramView loaded;
    if (!NgramLoader::Load(memory, loaded)) {
        Reset();
        return false;
    }
    view_ = loaded;
    return true;
}

void NgramModel::Reset() {
    view_ = NgramView{};
}

bool NgramModel::is_loaded() const {
    return view_.header != nullptr;
}

bool NgramModel::FindWordId(const std::string& word, uint32_t& output) const {
    size_t first = 0;
    size_t last = view_.vocabulary_count;
    while (first < last) {
        const size_t middle = first + (last - first) / 2;
        const int comparison = compare_word(
            view_.vocabulary[middle], view_.vocabulary_blob, word);
        if (comparison < 0) {
            first = middle + 1;
        } else {
            last = middle;
        }
    }
    if (first == view_.vocabulary_count ||
        compare_word(view_.vocabulary[first], view_.vocabulary_blob, word) != 0) {
        return false;
    }
    output = static_cast<uint32_t>(first);
    return true;
}

float NgramModel::LookupUnigram(uint32_t word_id) const {
    const auto* first = view_.unigrams;
    const auto* last = first + view_.unigram_count;
    const auto found = std::lower_bound(first, last, word_id,
        [](const UnigramRecord& record, uint32_t id) {
            return record.word_id < id;
        });
    return found != last && found->word_id == word_id
        ? found->log_probability : kFloorLogProbability;
}

bool NgramModel::LookupBigram(
    uint32_t previous_word_id, uint32_t word_id, float& output) const {
    const auto key = std::make_pair(previous_word_id, word_id);
    const auto* first = view_.bigrams;
    const auto* last = first + view_.bigram_count;
    const auto found = std::lower_bound(first, last, key,
        [](const BigramRecord& record, const std::pair<uint32_t, uint32_t>& candidate) {
            return std::make_pair(record.previous_word_id, record.word_id) < candidate;
        });
    if (found == last || found->previous_word_id != previous_word_id ||
        found->word_id != word_id) {
        return false;
    }
    output = found->log_probability;
    return true;
}

bool NgramModel::LookupTrigram(
    uint32_t first_word_id, uint32_t second_word_id, uint32_t word_id,
    float& output) const {
    const auto key = std::make_tuple(first_word_id, second_word_id, word_id);
    const auto* first = view_.trigrams;
    const auto* last = first + view_.trigram_count;
    const auto found = std::lower_bound(first, last, key,
        [](const TrigramRecord& record,
           const std::tuple<uint32_t, uint32_t, uint32_t>& candidate) {
            return std::make_tuple(record.first_word_id, record.second_word_id,
                                   record.word_id) < candidate;
        });
    if (found == last || found->first_word_id != first_word_id ||
        found->second_word_id != second_word_id || found->word_id != word_id) {
        return false;
    }
    output = found->log_probability;
    return true;
}

float NgramModel::score(const std::vector<std::string>& words) const {
    if (!is_loaded() || words.empty()) {
        return 0.0F;
    }
    std::vector<uint32_t> ids;
    ids.reserve(words.size());
    for (const std::string& word : words) {
        uint32_t word_id = 0;
        if (!FindWordId(word, word_id)) {
            ids.push_back(static_cast<uint32_t>(view_.vocabulary_count));
        } else {
            ids.push_back(word_id);
        }
    }

    float total = 0.0F;
    for (size_t index = 0; index < ids.size(); ++index) {
        float probability = kFloorLogProbability;
        if (ids[index] < view_.vocabulary_count) {
            bool found = false;
            if (index >= 2 && ids[index - 2] < view_.vocabulary_count &&
                ids[index - 1] < view_.vocabulary_count) {
                found = LookupTrigram(ids[index - 2], ids[index - 1], ids[index], probability);
            }
            if (!found && index >= 1 && ids[index - 1] < view_.vocabulary_count) {
                found = LookupBigram(ids[index - 1], ids[index], probability);
            }
            if (!found) {
                probability = LookupUnigram(ids[index]);
            }
        }
        total += probability;
    }
    return total / static_cast<float>(ids.size());
}

LanguageModelManager::LanguageModelManager(
    std::shared_ptr<const lexicon::IResourceProvider> provider)
    : provider_(std::move(provider)) {}

bool LanguageModelManager::Load(const std::string& resource_id) {
    Reset();
    if (provider_ == nullptr || resource_id.empty()) {
        return false;
    }
    const auto resource = provider_->Open(resource_id);
    if (resource == nullptr || !model_.Load(resource->view())) {
        return false;
    }
    resource_ = resource;
    return true;
}

void LanguageModelManager::Reset() {
    model_.Reset();
    resource_.reset();
}

bool LanguageModelManager::is_loaded() const {
    return resource_ != nullptr && model_.is_loaded();
}

const ILanguageModel* LanguageModelManager::model() const {
    return is_loaded() ? &model_ : nullptr;
}

} // namespace nian::input::language

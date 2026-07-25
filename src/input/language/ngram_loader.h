#ifndef NIAN_INPUT_LANGUAGE_NGRAM_LOADER_H_
#define NIAN_INPUT_LANGUAGE_NGRAM_LOADER_H_

#include "input/language/ngram_format.h"
#include "input/lexicon/resource_provider.h"

#include <cstddef>

namespace nian::input::language {

struct NgramView {
    const NgramHeader* header = nullptr;
    const VocabularyRecord* vocabulary = nullptr;
    const uint8_t* vocabulary_blob = nullptr;
    size_t vocabulary_blob_size = 0;
    const UnigramRecord* unigrams = nullptr;
    const BigramRecord* bigrams = nullptr;
    const TrigramRecord* trigrams = nullptr;
    size_t vocabulary_count = 0;
    size_t unigram_count = 0;
    size_t bigram_count = 0;
    size_t trigram_count = 0;
};

class NgramLoader {
public:
    static bool Load(lexicon::MemoryView memory, NgramView& output);
};

} // namespace nian::input::language

#endif // NIAN_INPUT_LANGUAGE_NGRAM_LOADER_H_

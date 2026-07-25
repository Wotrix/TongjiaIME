#include "input/language/ngram_loader.h"

#include <cmath>
#include <cstring>
#include <limits>

namespace nian::input::language {
namespace {

bool range_is_valid(uint64_t offset, uint64_t size, size_t total_size) {
    return offset <= total_size && size <= total_size - offset;
}

bool aligned(uint64_t offset, size_t alignment) {
    return alignment != 0 && offset % alignment == 0;
}

template <typename T>
bool section_is_valid(uint64_t offset, uint64_t count, size_t total_size) {
    return count <= std::numeric_limits<uint64_t>::max() / sizeof(T) &&
        range_is_valid(offset, count * sizeof(T), total_size) &&
        aligned(offset, alignof(T));
}

template <typename T>
bool section_ends_before(uint64_t offset, uint64_t count, uint64_t limit) {
    return count <= std::numeric_limits<uint64_t>::max() / sizeof(T) &&
        offset <= limit && count * sizeof(T) <= limit - offset;
}

int compare_words(
    const VocabularyRecord& lhs,
    const VocabularyRecord& rhs,
    const uint8_t* blob) {
    const size_t common = std::min<size_t>(lhs.word_length, rhs.word_length);
    const int comparison = std::memcmp(
        blob + lhs.word_offset, blob + rhs.word_offset, common);
    if (comparison != 0) {
        return comparison;
    }
    return lhs.word_length < rhs.word_length ? -1 :
        lhs.word_length > rhs.word_length ? 1 : 0;
}

bool valid_probability(float value) {
    return std::isfinite(value) && value <= 0.0F;
}

} // namespace

uint32_t NgramCrc32(const uint8_t* data, size_t size) {
    uint32_t crc = 0xFFFFFFFFU;
    for (size_t index = 0; index < size; ++index) {
        crc ^= data[index];
        for (uint32_t bit = 0; bit < 8; ++bit) {
            crc = (crc >> 1U) ^ (0xEDB88320U & (0U - (crc & 1U)));
        }
    }
    return ~crc;
}

bool NgramLoader::Load(lexicon::MemoryView memory, NgramView& output) {
    output = NgramView{};
    if (memory.data == nullptr || memory.size < sizeof(NgramHeader)) {
        return false;
    }

    NgramHeader header{};
    std::memcpy(&header, memory.data, sizeof(header));
    if (std::memcmp(header.magic, kNgramMagic, sizeof(kNgramMagic)) != 0 ||
        header.version != kNgramVersion ||
        header.header_size != sizeof(NgramHeader) ||
        header.byte_order != kNgramLittleEndian ||
        header.order < 1 || header.order > 3 ||
        (header.order < 2 && header.bigram_count != 0) ||
        (header.order < 3 && header.trigram_count != 0) ||
        header.unigram_count != header.vocabulary_count ||
        header.file_size != memory.size ||
        header.vocabulary_count > std::numeric_limits<size_t>::max() ||
        header.vocabulary_count > std::numeric_limits<uint32_t>::max() ||
        header.unigram_count > std::numeric_limits<size_t>::max() ||
        header.bigram_count > std::numeric_limits<size_t>::max() ||
        header.trigram_count > std::numeric_limits<size_t>::max() ||
        header.vocabulary_offset < header.header_size ||
        header.vocabulary_blob_offset < header.vocabulary_offset ||
        header.unigram_offset < header.vocabulary_blob_offset ||
        header.bigram_offset < header.unigram_offset ||
        header.trigram_offset < header.bigram_offset ||
        !section_ends_before<VocabularyRecord>(
            header.vocabulary_offset, header.vocabulary_count,
            header.vocabulary_blob_offset) ||
        !section_ends_before<UnigramRecord>(
            header.unigram_offset, header.unigram_count, header.bigram_offset) ||
        !section_ends_before<BigramRecord>(
            header.bigram_offset, header.bigram_count, header.trigram_offset) ||
        !section_is_valid<VocabularyRecord>(
            header.vocabulary_offset, header.vocabulary_count, memory.size) ||
        !section_is_valid<UnigramRecord>(
            header.unigram_offset, header.unigram_count, memory.size) ||
        !section_is_valid<BigramRecord>(
            header.bigram_offset, header.bigram_count, memory.size) ||
        !section_is_valid<TrigramRecord>(
            header.trigram_offset, header.trigram_count, memory.size) ||
        !range_is_valid(header.vocabulary_blob_offset,
                        header.unigram_offset - header.vocabulary_blob_offset,
                        memory.size) ||
        NgramCrc32(memory.data + header.header_size,
                   memory.size - header.header_size) != header.content_crc32) {
        return false;
    }

    const auto* vocabulary = reinterpret_cast<const VocabularyRecord*>(
        memory.data + header.vocabulary_offset);
    const auto* unigrams = reinterpret_cast<const UnigramRecord*>(
        memory.data + header.unigram_offset);
    const auto* bigrams = reinterpret_cast<const BigramRecord*>(
        memory.data + header.bigram_offset);
    const auto* trigrams = reinterpret_cast<const TrigramRecord*>(
        memory.data + header.trigram_offset);
    const uint8_t* blob = memory.data + header.vocabulary_blob_offset;
    const size_t blob_size = static_cast<size_t>(
        header.unigram_offset - header.vocabulary_blob_offset);
    const size_t vocabulary_count = static_cast<size_t>(header.vocabulary_count);

    for (size_t index = 0; index < vocabulary_count; ++index) {
        const VocabularyRecord& record = vocabulary[index];
        if (record.word_length == 0 ||
            !range_is_valid(record.word_offset, record.word_length, blob_size) ||
            (index > 0 && compare_words(vocabulary[index - 1], record, blob) >= 0)) {
            return false;
        }
    }
    for (size_t index = 0; index < header.unigram_count; ++index) {
        if (unigrams[index].word_id != index ||
            !valid_probability(unigrams[index].log_probability) ||
            (index > 0 && unigrams[index - 1].word_id >= unigrams[index].word_id)) {
            return false;
        }
    }
    for (size_t index = 0; index < header.bigram_count; ++index) {
        const BigramRecord& record = bigrams[index];
        if (record.previous_word_id >= vocabulary_count ||
            record.word_id >= vocabulary_count ||
            !valid_probability(record.log_probability) ||
            (index > 0 && (bigrams[index - 1].previous_word_id > record.previous_word_id ||
             (bigrams[index - 1].previous_word_id == record.previous_word_id &&
              bigrams[index - 1].word_id >= record.word_id)))) {
            return false;
        }
    }
    for (size_t index = 0; index < header.trigram_count; ++index) {
        const TrigramRecord& record = trigrams[index];
        if (record.first_word_id >= vocabulary_count ||
            record.second_word_id >= vocabulary_count ||
            record.word_id >= vocabulary_count ||
            !valid_probability(record.log_probability) ||
            (index > 0 && (trigrams[index - 1].first_word_id > record.first_word_id ||
             (trigrams[index - 1].first_word_id == record.first_word_id &&
              (trigrams[index - 1].second_word_id > record.second_word_id ||
               (trigrams[index - 1].second_word_id == record.second_word_id &&
                trigrams[index - 1].word_id >= record.word_id)))))) {
            return false;
        }
    }

    output.header = reinterpret_cast<const NgramHeader*>(memory.data);
    output.vocabulary = vocabulary;
    output.vocabulary_blob = blob;
    output.vocabulary_blob_size = blob_size;
    output.unigrams = unigrams;
    output.bigrams = bigrams;
    output.trigrams = trigrams;
    output.vocabulary_count = vocabulary_count;
    output.unigram_count = static_cast<size_t>(header.unigram_count);
    output.bigram_count = static_cast<size_t>(header.bigram_count);
    output.trigram_count = static_cast<size_t>(header.trigram_count);
    return true;
}

} // namespace nian::input::language

#ifndef NIAN_INPUT_LANGUAGE_NGRAM_FORMAT_H_
#define NIAN_INPUT_LANGUAGE_NGRAM_FORMAT_H_

#include <cstddef>
#include <cstdint>

namespace nian::input::language {

inline constexpr char kNgramMagic[8] = {'N', 'I', 'A', 'N', 'G', 'R', 'M', '\0'};
inline constexpr uint32_t kNgramVersion = 1;
inline constexpr uint32_t kNgramLittleEndian = 0x01020304U;

#pragma pack(push, 1)
struct NgramHeader {
    char magic[8];
    uint32_t version;
    uint32_t header_size;
    uint32_t byte_order;
    uint32_t order;
    uint64_t vocabulary_count;
    uint64_t unigram_count;
    uint64_t bigram_count;
    uint64_t trigram_count;
    uint64_t vocabulary_offset;
    uint64_t vocabulary_blob_offset;
    uint64_t unigram_offset;
    uint64_t bigram_offset;
    uint64_t trigram_offset;
    uint64_t file_size;
    uint32_t content_crc32;
    uint32_t reserved;
};

struct VocabularyRecord {
    uint64_t word_offset;
    uint32_t word_length;
    uint32_t reserved;
};

struct UnigramRecord {
    uint32_t word_id;
    float log_probability;
};

struct BigramRecord {
    uint32_t previous_word_id;
    uint32_t word_id;
    float log_probability;
};

struct TrigramRecord {
    uint32_t first_word_id;
    uint32_t second_word_id;
    uint32_t word_id;
    float log_probability;
};
#pragma pack(pop)

static_assert(sizeof(NgramHeader) == 112, "Unexpected ngram header layout");
static_assert(sizeof(VocabularyRecord) == 16, "Unexpected vocabulary layout");
static_assert(sizeof(UnigramRecord) == 8, "Unexpected unigram layout");
static_assert(sizeof(BigramRecord) == 12, "Unexpected bigram layout");
static_assert(sizeof(TrigramRecord) == 16, "Unexpected trigram layout");

uint32_t NgramCrc32(const uint8_t* data, size_t size);

} // namespace nian::input::language

#endif // NIAN_INPUT_LANGUAGE_NGRAM_FORMAT_H_

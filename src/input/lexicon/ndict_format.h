#ifndef NIAN_INPUT_LEXICON_NDICT_FORMAT_H_
#define NIAN_INPUT_LEXICON_NDICT_FORMAT_H_

#include <cstddef>
#include <cstdint>

namespace nian::input::lexicon {

inline constexpr char kNdictMagic[8] = {'N', 'I', 'A', 'N', 'D', 'C', 'T', '\0'};
inline constexpr uint32_t kNdictVersion = 1;
inline constexpr uint32_t kNdictLittleEndian = 0x01020304U;
inline constexpr uint32_t kNdictPrefixTopK = 10;

enum class NdictDictionaryType : uint32_t {
    Core = 1,
    Tech = 2,
};

enum class NdictSectionType : uint32_t {
    DatBase = 1,
    DatCheck = 2,
    Terminal = 3,
    Entry = 4,
    WordBlob = 5,
    Metadata = 6,
    PrefixTopKRange = 7,
    PrefixTopKEntry = 8,
    EntryTerminalState = 9,
    JianpinIndex = 10,
    JianpinBlob = 11,
    SparseTerminal = 12,
};

#pragma pack(push, 1)
struct NdictHeader {
    char magic[8];
    uint32_t version;
    uint32_t header_size;
    uint32_t byte_order;
    uint32_t dictionary_type;
    uint64_t entry_count;
    uint64_t key_count;
    uint32_t section_count;
    uint32_t reserved0;
    uint64_t section_directory_offset;
    uint64_t file_size;
    uint8_t source_sha256[32];
    uint32_t content_crc32;
    uint32_t reserved1;
};

struct NdictSection {
    NdictSectionType type;
    uint32_t flags;
    uint64_t offset;
    uint64_t size;
    uint64_t count;
    uint32_t stride;
    uint32_t reserved;
};

struct NdictSparseTerminalRecord {
    uint32_t state;
    uint32_t entry_begin;
    uint32_t entry_count;
};

struct NdictTerminalRecord {
    uint64_t entry_begin;
    uint32_t entry_count;
    uint32_t reserved;
};

struct NdictEntryRecord {
    uint64_t word_offset;
    uint32_t word_length;
    uint32_t frequency;
    uint32_t flags;
    uint32_t source;
};

struct NdictPrefixTopKRangeRecord {
    uint32_t entry_begin;
    uint16_t entry_count;
};

struct NdictJianpinRecord {
    uint64_t jianpin_offset;
    uint32_t jianpin_length;
    uint32_t entry_index;
    uint64_t pinyin_offset;
    uint32_t pinyin_length;
};
#pragma pack(pop)

static_assert(sizeof(NdictHeader) == 104, "Unexpected ndict header layout");
static_assert(sizeof(NdictSection) == 40, "Unexpected ndict section layout");
static_assert(sizeof(NdictTerminalRecord) == 16, "Unexpected terminal layout");
static_assert(sizeof(NdictEntryRecord) == 24, "Unexpected entry layout");
static_assert(sizeof(NdictPrefixTopKRangeRecord) == 6,
              "Unexpected prefix top-k range layout");
static_assert(sizeof(NdictJianpinRecord) == 28,
              "Unexpected jianpin record layout");

NdictHeader MakeNdictHeader(
    NdictDictionaryType dictionary_type,
    uint64_t entry_count,
    uint64_t key_count,
    uint32_t section_count,
    uint64_t file_size);

uint32_t NdictCrc32(const uint8_t* data, size_t size);

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_NDICT_FORMAT_H_

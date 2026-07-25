#include "input/lexicon/ndict_format.h"

#include <cstring>

namespace nian::input::lexicon {

NdictHeader MakeNdictHeader(
    NdictDictionaryType dictionary_type,
    uint64_t entry_count,
    uint64_t key_count,
    uint32_t section_count,
    uint64_t file_size) {
    NdictHeader header{};
    std::memcpy(header.magic, kNdictMagic, sizeof(kNdictMagic));
    header.version = kNdictVersion;
    header.header_size = sizeof(NdictHeader);
    header.byte_order = kNdictLittleEndian;
    header.dictionary_type = static_cast<uint32_t>(dictionary_type);
    header.entry_count = entry_count;
    header.key_count = key_count;
    header.section_count = section_count;
    header.section_directory_offset = sizeof(NdictHeader);
    header.file_size = file_size;
    return header;
}

uint32_t NdictCrc32(const uint8_t* data, size_t size) {
    uint32_t crc = 0xFFFFFFFFU;
    for (size_t index = 0; index < size; ++index) {
        crc ^= data[index];
        for (uint32_t bit = 0; bit < 8; ++bit) {
            const uint32_t mask = 0U - (crc & 1U);
            crc = (crc >> 1U) ^ (0xEDB88320U & mask);
        }
    }
    return ~crc;
}

} // namespace nian::input::lexicon

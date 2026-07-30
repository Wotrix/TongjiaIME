#include "input/lexicon/ndict_loader.h"

#include <cstdint>
#include <cstring>
#include <limits>

namespace nian::input::lexicon {
namespace {

bool RangeIsValid(uint64_t offset, uint64_t size, size_t total_size) {
    return offset <= total_size && size <= total_size - offset;
}

bool IsAligned(uint64_t offset, size_t alignment) {
    return alignment != 0 && offset % alignment == 0;
}

bool IsMemoryAligned(const uint8_t* data, uint64_t offset, size_t alignment) {
    if (!IsAligned(offset, alignment)) {
        return false;
    }
    const auto address = reinterpret_cast<uintptr_t>(data + static_cast<size_t>(offset));
    return address % alignment == 0;
}

template <typename T>
bool ReadObject(MemoryView memory, uint64_t offset, T& output) {
    if (!RangeIsValid(offset, sizeof(T), memory.size)) {
        return false;
    }
    std::memcpy(&output, memory.data + static_cast<size_t>(offset), sizeof(T));
    return true;
}

bool ReadSection(
    MemoryView memory,
    uint64_t directory_offset,
    uint32_t index,
    NdictSection& output) {
    const uint64_t offset = directory_offset +
        static_cast<uint64_t>(index) * sizeof(NdictSection);
    return ReadObject(memory, offset, output);
}

bool HasExpectedLayout(const NdictSection& section, size_t count, size_t stride) {
    if (section.count != count || section.stride != stride) {
        return false;
    }
    if (count > std::numeric_limits<uint64_t>::max() / stride) {
        return false;
    }
    return section.size == count * stride;
}

} // namespace

bool NdictLoader::Load(MemoryView memory, NdictView& output) {
    output = NdictView{};
    if (memory.data == nullptr || memory.size < sizeof(NdictHeader)) {
        return false;
    }

    NdictHeader header{};
    if (!ReadObject(memory, 0, header) ||
        std::memcmp(header.magic, kNdictMagic, sizeof(kNdictMagic)) != 0 ||
        header.version != kNdictVersion ||
        header.header_size != sizeof(NdictHeader) ||
        header.byte_order != kNdictLittleEndian ||
        header.file_size != memory.size ||
        header.section_count < 5 ||
        !RangeIsValid(
            header.section_directory_offset,
            static_cast<uint64_t>(header.section_count) * sizeof(NdictSection),
            memory.size) ||
        NdictCrc32(memory.data + header.header_size,
                   memory.size - header.header_size) != header.content_crc32) {
        return false;
    }

    NdictSection base{};
    NdictSection check{};
    NdictSection terminal{};
    NdictSection entries{};
    NdictSection word_blob{};
    bool has_base = false;
    bool has_check = false;
    bool has_terminal = false;
    bool has_entries = false;
    bool has_word_blob = false;
    for (uint32_t index = 0; index < header.section_count; ++index) {
        NdictSection section{};
        if (!ReadSection(memory, header.section_directory_offset, index, section) ||
            !RangeIsValid(section.offset, section.size, memory.size)) {
            return false;
        }
        switch (section.type) {
        case NdictSectionType::DatBase:
            if (has_base) return false;
            base = section;
            has_base = true;
            break;
        case NdictSectionType::DatCheck:
            if (has_check) return false;
            check = section;
            has_check = true;
            break;
        case NdictSectionType::SparseTerminal:
            if (has_terminal) return false;
            terminal = section;
            has_terminal = true;
            break;
        case NdictSectionType::Entry:
            if (has_entries) return false;
            entries = section;
            has_entries = true;
            break;
        case NdictSectionType::WordBlob:
            if (has_word_blob) return false;
            word_blob = section;
            has_word_blob = true;
            break;
        default:
            break;
        }
    }

    if (!has_base || !has_check || !has_terminal || !has_entries ||
        !has_word_blob || base.count < 2 ||
        base.count != check.count ||
        entries.count != header.entry_count ||
        !HasExpectedLayout(base, static_cast<size_t>(base.count), sizeof(uint32_t)) ||
        !HasExpectedLayout(check, static_cast<size_t>(check.count), sizeof(uint32_t)) ||
        !HasExpectedLayout(terminal, static_cast<size_t>(terminal.count),
                           sizeof(NdictSparseTerminalRecord)) ||
        !HasExpectedLayout(entries, static_cast<size_t>(entries.count),
                           sizeof(NdictEntryRecord)) ||
        word_blob.stride != 1 || word_blob.count != word_blob.size ||
        !IsMemoryAligned(memory.data, base.offset, alignof(uint32_t)) ||
        !IsMemoryAligned(memory.data, check.offset, alignof(uint32_t)) ||
        !IsMemoryAligned(memory.data, terminal.offset, alignof(NdictSparseTerminalRecord)) ||
        !IsMemoryAligned(memory.data, entries.offset, alignof(NdictEntryRecord))) {
        return false;
    }

    const auto* sparse_terminal_records = reinterpret_cast<const NdictSparseTerminalRecord*>(
        memory.data + terminal.offset);
    const auto* entry_records = reinterpret_cast<const NdictEntryRecord*>(
        memory.data + entries.offset);
    for (size_t index = 0; index < terminal.count; ++index) {
        NdictSparseTerminalRecord record{};
        if (!ReadObject(memory, terminal.offset +
                        static_cast<uint64_t>(index) * sizeof(record), record) ||
            record.entry_begin > entries.count ||
            record.entry_count > entries.count - record.entry_begin) {
            return false;
        }
        if (index > 0) {
            NdictSparseTerminalRecord prev{};
            if (!ReadObject(memory, terminal.offset +
                            static_cast<uint64_t>(index - 1) * sizeof(record), prev) ||
                prev.state >= record.state) {
                return false;
            }
        }
    }
    for (size_t index = 0; index < entries.count; ++index) {
        NdictEntryRecord record{};
        if (!ReadObject(memory, entries.offset +
                        static_cast<uint64_t>(index) * sizeof(record), record) ||
            record.word_offset > word_blob.size ||
            record.word_length > word_blob.size - record.word_offset) {
            return false;
        }
    }

    output.header = reinterpret_cast<const NdictHeader*>(memory.data);
    output.base = reinterpret_cast<const uint32_t*>(memory.data + base.offset);
    output.check = reinterpret_cast<const uint32_t*>(memory.data + check.offset);
    output.sparse_terminal = sparse_terminal_records;
    output.sparse_terminal_count = static_cast<size_t>(terminal.count);
    output.entries = entry_records;
    output.word_blob = memory.data + word_blob.offset;
    output.state_count = static_cast<size_t>(base.count);
    output.entry_count = static_cast<size_t>(entries.count);
    output.word_blob_size = static_cast<size_t>(word_blob.size);
    return true;
}

} // namespace nian::input::lexicon

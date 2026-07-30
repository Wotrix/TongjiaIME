#ifndef NIAN_INPUT_LEXICON_NDICT_LOADER_H_
#define NIAN_INPUT_LEXICON_NDICT_LOADER_H_

#include "input/lexicon/ndict_format.h"
#include "input/lexicon/resource_provider.h"

#include <cstddef>
#include <cstdint>

namespace nian::input::lexicon {

struct NdictView {
    const NdictHeader* header = nullptr;
    const uint32_t* base = nullptr;
    const uint32_t* check = nullptr;
    const NdictSparseTerminalRecord* sparse_terminal = nullptr;
    size_t sparse_terminal_count = 0;
    const NdictEntryRecord* entries = nullptr;
    const uint8_t* word_blob = nullptr;
    size_t state_count = 0;
    size_t entry_count = 0;
    size_t word_blob_size = 0;
};

class NdictLoader {
public:
    static bool Load(MemoryView memory, NdictView& output);
};

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_NDICT_LOADER_H_

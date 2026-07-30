#include "input/lexicon/static_dictionary.h"

#include <algorithm>
#include <cstddef>
#include <cstring>
#include <limits>
#include <string>
#include <utility>

namespace nian::input::lexicon {
namespace {

bool EntryPriority(const engine::DictEntry& lhs, const engine::DictEntry& rhs) {
    if (lhs.frequency != rhs.frequency) {
        return lhs.frequency > rhs.frequency;
    }
    if (lhs.word != rhs.word) {
        return lhs.word < rhs.word;
    }
    return lhs.pinyin < rhs.pinyin;
}

bool RangeIsValid(uint64_t offset, uint64_t size, size_t total_size) {
    return offset <= total_size && size <= total_size - offset;
}

bool HasExpectedLayout(const NdictSection& section, size_t count, size_t stride) {
    return section.count == count && section.stride == stride &&
        count <= std::numeric_limits<uint64_t>::max() / stride &&
        section.size == count * stride;
}

uint32_t ReadUint32(const uint8_t* data) {
    uint32_t value = 0;
    std::memcpy(&value, data, sizeof(value));
    return value;
}

bool IsLowerAscii(const uint8_t* data, uint32_t size) {
    for (uint32_t index = 0; index < size; ++index) {
        if (data[index] < 'a' || data[index] > 'z') {
            return false;
        }
    }
    return true;
}

NdictJianpinRecord ReadJianpinRecord(const uint8_t* data) {
    NdictJianpinRecord record{};
    std::memcpy(&record, data, sizeof(record));
    return record;
}

int CompareJianpinRecord(
    const uint8_t* record_data,
    const std::string& jianpin,
    const uint8_t* blob) {
    const NdictJianpinRecord record = ReadJianpinRecord(record_data);
    const size_t common = std::min<size_t>(record.jianpin_length, jianpin.size());
    const int comparison = std::memcmp(
        blob + record.jianpin_offset, jianpin.data(), common);
    if (comparison != 0) {
        return comparison;
    }
    return record.jianpin_length < jianpin.size() ? -1 :
        record.jianpin_length > jianpin.size() ? 1 : 0;
}

int CompareJianpinRecords(
    const uint8_t* lhs_data,
    const uint8_t* rhs_data,
    const uint8_t* blob) {
    const NdictJianpinRecord lhs = ReadJianpinRecord(lhs_data);
    const NdictJianpinRecord rhs = ReadJianpinRecord(rhs_data);
    const size_t common = std::min(lhs.jianpin_length, rhs.jianpin_length);
    const int comparison = std::memcmp(
        blob + lhs.jianpin_offset, blob + rhs.jianpin_offset, common);
    if (comparison != 0) {
        return comparison;
    }
    return lhs.jianpin_length < rhs.jianpin_length ? -1 :
        lhs.jianpin_length > rhs.jianpin_length ? 1 : 0;
}

} // namespace

StaticDictionary::StaticDictionary(std::shared_ptr<const IResourceProvider> provider)
    : provider_(std::move(provider)) {}

bool StaticDictionary::open(const std::string& resource_id) {
    close();
    if (provider_ == nullptr || resource_id.empty()) {
        return false;
    }
    std::shared_ptr<const ReadOnlyResource> resource = provider_->Open(resource_id);
    if (resource == nullptr) {
        return false;
    }
    const MemoryView memory = resource->view();
    NdictView loaded;
    if (!NdictLoader::Load(memory, loaded)) {
        return false;
    }
    view_ = loaded;
    if (!LoadPrefixTopK(memory) || !LoadJianpinIndex(memory)) {
        close();
        return false;
    }
    resource_ = std::move(resource);
    return true;
}

void StaticDictionary::close() {
    view_ = NdictView{};
    resource_.reset();
    prefix_top_k_ranges_ = nullptr;
    prefix_top_k_entries_ = nullptr;
    entry_terminal_states_ = nullptr;
    prefix_top_k_entry_count_ = 0;
    jianpin_index_ = nullptr;
    jianpin_blob_ = nullptr;
    jianpin_index_count_ = 0;
}

bool StaticDictionary::is_open() const {
    return resource_ != nullptr && view_.header != nullptr;
}

uint32_t StaticDictionary::Walk(const std::string& pinyin) const {
    if (!is_open() || pinyin.empty()) {
        return kInvalidState;
    }
    uint32_t state = 1;
    for (const char character : pinyin) {
        if (character < 'a' || character > 'z') {
            return kInvalidState;
        }
        const uint64_t child = static_cast<uint64_t>(view_.base[state]) +
            static_cast<uint32_t>(character - 'a' + 1);
        if (child >= view_.state_count || view_.check[child] != state) {
            return kInvalidState;
        }
        state = static_cast<uint32_t>(child);
    }
    return state;
}

bool StaticDictionary::LoadPrefixTopK(MemoryView memory) {
    prefix_top_k_ranges_ = nullptr;
    prefix_top_k_entries_ = nullptr;
    entry_terminal_states_ = nullptr;
    prefix_top_k_entry_count_ = 0;
    if (memory.data == nullptr || memory.size < sizeof(NdictHeader)) {
        return false;
    }

    NdictHeader header{};
    std::memcpy(&header, memory.data, sizeof(header));
    const uint64_t directory_size =
        static_cast<uint64_t>(header.section_count) * sizeof(NdictSection);
    if (!RangeIsValid(header.section_directory_offset, directory_size, memory.size)) {
        return false;
    }

    NdictSection range_section{};
    NdictSection entry_section{};
    NdictSection state_section{};
    bool found_range = false;
    bool found_entries = false;
    bool found_states = false;
    for (uint32_t index = 0; index < header.section_count; ++index) {
        NdictSection section{};
        const uint64_t offset = header.section_directory_offset +
            static_cast<uint64_t>(index) * sizeof(NdictSection);
        std::memcpy(&section, memory.data + offset, sizeof(section));
        if (!RangeIsValid(section.offset, section.size, memory.size)) {
            return false;
        }
        switch (section.type) {
        case NdictSectionType::PrefixTopKRange:
            if (found_range) {
                return false;
            }
            range_section = section;
            found_range = true;
            break;
        case NdictSectionType::PrefixTopKEntry:
            if (found_entries) {
                return false;
            }
            entry_section = section;
            found_entries = true;
            break;
        case NdictSectionType::EntryTerminalState:
            if (found_states) {
                return false;
            }
            state_section = section;
            found_states = true;
            break;
        default:
            break;
        }
    }

    if (!found_range && !found_entries && !found_states) {
        return true;
    }
    if (!found_range || !found_entries || !found_states ||
        !HasExpectedLayout(range_section, view_.state_count,
                           sizeof(NdictPrefixTopKRangeRecord)) ||
        entry_section.stride != sizeof(uint32_t) ||
        entry_section.size != entry_section.count * sizeof(uint32_t) ||
        !HasExpectedLayout(state_section, view_.entry_count, sizeof(uint32_t))) {
        return false;
    }

    prefix_top_k_ranges_ = memory.data + range_section.offset;
    prefix_top_k_entries_ = memory.data + entry_section.offset;
    entry_terminal_states_ = memory.data + state_section.offset;
    prefix_top_k_entry_count_ = static_cast<size_t>(entry_section.count);
    for (size_t state = 0; state < view_.state_count; ++state) {
        NdictPrefixTopKRangeRecord range{};
        std::memcpy(&range, prefix_top_k_ranges_ +
                        state * sizeof(NdictPrefixTopKRangeRecord), sizeof(range));
        if (range.entry_count > kNdictPrefixTopK ||
            range.entry_begin > prefix_top_k_entry_count_ ||
            range.entry_count > prefix_top_k_entry_count_ - range.entry_begin) {
            close();
            return false;
        }
    }
    return true;
}

bool StaticDictionary::HasPrefixTopK() const {
    return prefix_top_k_ranges_ != nullptr && prefix_top_k_entries_ != nullptr &&
        entry_terminal_states_ != nullptr;
}

bool StaticDictionary::LoadJianpinIndex(MemoryView memory) {
    jianpin_index_ = nullptr;
    jianpin_blob_ = nullptr;
    jianpin_index_count_ = 0;

    NdictHeader header{};
    std::memcpy(&header, memory.data, sizeof(header));
    NdictSection index_section{};
    NdictSection blob_section{};
    bool found_index = false;
    bool found_blob = false;
    for (uint32_t index = 0; index < header.section_count; ++index) {
        NdictSection section{};
        const uint64_t offset = header.section_directory_offset +
            static_cast<uint64_t>(index) * sizeof(NdictSection);
        std::memcpy(&section, memory.data + offset, sizeof(section));
        if (section.type == NdictSectionType::JianpinIndex) {
            if (found_index) {
                return false;
            }
            index_section = section;
            found_index = true;
        } else if (section.type == NdictSectionType::JianpinBlob) {
            if (found_blob) {
                return false;
            }
            blob_section = section;
            found_blob = true;
        }
    }
    if (!found_index && !found_blob) {
        return true;
    }
    if (!found_index || !found_blob ||
        index_section.stride != sizeof(NdictJianpinRecord) ||
        index_section.count > std::numeric_limits<uint64_t>::max() /
            sizeof(NdictJianpinRecord) ||
        index_section.size != index_section.count * sizeof(NdictJianpinRecord) ||
        blob_section.stride != 1 || blob_section.count != blob_section.size ||
        !RangeIsValid(index_section.offset, index_section.size, memory.size) ||
        !RangeIsValid(blob_section.offset, blob_section.size, memory.size)) {
        return false;
    }

    const uint8_t* index_data = memory.data + index_section.offset;
    const uint8_t* blob = memory.data + blob_section.offset;
    const size_t index_count = static_cast<size_t>(index_section.count);
    const size_t blob_size = static_cast<size_t>(blob_section.size);
    for (size_t index = 0; index < index_count; ++index) {
        const uint8_t* record_data = index_data + index * sizeof(NdictJianpinRecord);
        const NdictJianpinRecord record = ReadJianpinRecord(record_data);
        if (record.entry_index >= view_.entry_count || record.jianpin_length == 0 ||
            record.pinyin_length == 0 ||
            !RangeIsValid(record.jianpin_offset, record.jianpin_length, blob_size) ||
            !RangeIsValid(record.pinyin_offset, record.pinyin_length, blob_size) ||
            !IsLowerAscii(blob + record.jianpin_offset, record.jianpin_length) ||
            !IsLowerAscii(blob + record.pinyin_offset, record.pinyin_length) ||
            (index > 0 && CompareJianpinRecords(
                index_data + (index - 1) * sizeof(NdictJianpinRecord),
                record_data, blob) > 0)) {
            return false;
        }
    }
    jianpin_index_ = index_data;
    jianpin_blob_ = blob;
    jianpin_index_count_ = index_count;
    return true;
}

bool StaticDictionary::ReconstructPinyin(uint32_t state, std::string& output) const {
    output.clear();
    while (state != 1) {
        if (state == 0 || state >= view_.state_count) {
            return false;
        }
        const uint32_t parent = view_.check[state];
        if (parent == 0 || parent >= view_.state_count || state < view_.base[parent]) {
            return false;
        }
        const uint32_t code = state - view_.base[parent];
        if (code == 0 || code > 26) {
            return false;
        }
        output.push_back(static_cast<char>('a' + code - 1));
        state = parent;
    }
    std::reverse(output.begin(), output.end());
    return true;
}

void StaticDictionary::AppendPrefixTopK(
    uint32_t state,
    uint32_t limit,
    std::vector<engine::DictEntry>& output) const {
    NdictPrefixTopKRangeRecord range{};
    std::memcpy(&range, prefix_top_k_ranges_ +
                    state * sizeof(NdictPrefixTopKRangeRecord), sizeof(range));
    const uint32_t count = std::min<uint32_t>(range.entry_count, limit);
    for (uint32_t offset = 0; offset < count; ++offset) {
        const uint32_t entry_index = ReadUint32(
            prefix_top_k_entries_ +
            (static_cast<size_t>(range.entry_begin) + offset) * sizeof(uint32_t));
        if (entry_index >= view_.entry_count) {
            continue;
        }
        const uint32_t terminal_state = ReadUint32(
            entry_terminal_states_ + static_cast<size_t>(entry_index) * sizeof(uint32_t));
        std::string full_pinyin;
        if (!ReconstructPinyin(terminal_state, full_pinyin)) {
            continue;
        }
        const NdictEntryRecord& entry = view_.entries[entry_index];
        const char* word = reinterpret_cast<const char*>(view_.word_blob + entry.word_offset);
        output.emplace_back(std::string(word, entry.word_length),
                            std::move(full_pinyin), entry.frequency, entry.flags);
    }
}

const NdictSparseTerminalRecord* StaticDictionary::FindTerminal(uint32_t state) const {
    if (view_.sparse_terminal == nullptr || view_.sparse_terminal_count == 0) {
        return nullptr;
    }
    size_t lo = 0;
    size_t hi = view_.sparse_terminal_count;
    while (lo < hi) {
        const size_t mid = lo + (hi - lo) / 2;
        if (view_.sparse_terminal[mid].state < state) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if (lo < view_.sparse_terminal_count &&
        view_.sparse_terminal[lo].state == state) {
        return &view_.sparse_terminal[lo];
    }
    return nullptr;
}

void StaticDictionary::AppendEntries(
    uint32_t state,
    const std::string& pinyin,
    std::vector<engine::DictEntry>& output) const {
    const NdictSparseTerminalRecord* terminal = FindTerminal(state);
    if (terminal == nullptr) {
        return;
    }
    for (uint32_t index = 0; index < terminal->entry_count; ++index) {
        const NdictEntryRecord& entry = view_.entries[terminal->entry_begin + index];
        const char* word = reinterpret_cast<const char*>(
            view_.word_blob + entry.word_offset);
        output.emplace_back(
            std::string(word, entry.word_length), pinyin, entry.frequency, entry.flags);
    }
}

engine::DictResult StaticDictionary::search_exact(const std::string& pinyin) const {
    engine::DictResult result;
    result.exact_match = true;
    const uint32_t state = Walk(pinyin);
    if (state != kInvalidState) {
        AppendEntries(state, pinyin, result.entries);
    }
    return result;
}

bool StaticDictionary::has_prefix(const std::string& pinyin) const {
    return Walk(pinyin) != kInvalidState;
}

void StaticDictionary::CollectPrefix(
    uint32_t state,
    std::string& pinyin,
    std::vector<engine::DictEntry>& output) const {
    AppendEntries(state, pinyin, output);
    const uint32_t base = view_.base[state];
    for (uint32_t code = 1; code <= 26; ++code) {
        const uint64_t child = static_cast<uint64_t>(base) + code;
        if (child >= view_.state_count || view_.check[child] != state) {
            continue;
        }
        pinyin.push_back(static_cast<char>('a' + code - 1));
        CollectPrefix(static_cast<uint32_t>(child), pinyin, output);
        pinyin.pop_back();
    }
}

engine::DictResult StaticDictionary::search_prefix(
    const std::string& pinyin,
    uint32_t limit) const {
    engine::DictResult result;
    if (limit == 0) {
        return result;
    }
    const uint32_t state = Walk(pinyin);
    if (state == kInvalidState) {
        return result;
    }
    if (HasPrefixTopK() && limit <= kNdictPrefixTopK) {
        AppendPrefixTopK(state, limit, result.entries);
        return result;
    }
    std::string key = pinyin;
    CollectPrefix(state, key, result.entries);
    std::sort(result.entries.begin(), result.entries.end(), EntryPriority);
    if (result.entries.size() > limit) {
        result.entries.resize(limit);
    }
    return result;
}

engine::DictResult StaticDictionary::search_jianpin(
    const std::string& jianpin,
    uint32_t limit) const {
    engine::DictResult result;
    if (limit == 0 || jianpin_index_ == nullptr || jianpin.empty() ||
        !IsLowerAscii(reinterpret_cast<const uint8_t*>(jianpin.data()),
                      static_cast<uint32_t>(jianpin.size()))) {
        return result;
    }

    size_t first = 0;
    size_t last = jianpin_index_count_;
    while (first < last) {
        const size_t middle = first + (last - first) / 2;
        const uint8_t* record = jianpin_index_ +
            middle * sizeof(NdictJianpinRecord);
        if (CompareJianpinRecord(record, jianpin, jianpin_blob_) < 0) {
            first = middle + 1;
        } else {
            last = middle;
        }
    }

    for (size_t index = first; index < jianpin_index_count_ &&
         result.entries.size() < limit; ++index) {
        const uint8_t* record_data = jianpin_index_ +
            index * sizeof(NdictJianpinRecord);
        if (CompareJianpinRecord(record_data, jianpin, jianpin_blob_) != 0) {
            break;
        }
        const NdictJianpinRecord record = ReadJianpinRecord(record_data);
        const NdictEntryRecord& entry = view_.entries[record.entry_index];
        const char* word = reinterpret_cast<const char*>(view_.word_blob + entry.word_offset);
        const char* full_pinyin = reinterpret_cast<const char*>(
            jianpin_blob_ + record.pinyin_offset);
        result.entries.emplace_back(std::string(word, entry.word_length),
                                    std::string(full_pinyin, record.pinyin_length),
                                    entry.frequency);
    }
    return result;
}

engine::DictResult StaticDictionary::search_ninekey(
    const std::string& digits,
    uint32_t limit) const {
    engine::DictResult result;
    if (limit == 0 || digits.empty() || !is_open()) {
        return result;
    }

    static const char* kT9Map[10] = {
        "", "", "abc", "def", "ghi", "jkl", "mno", "pqrs", "tuv", "wxyz"
    };

    for (char ch : digits) {
        if (ch < '0' || ch > '9') {
            return result;
        }
    }

    std::vector<uint32_t> active = {1};
    std::vector<uint32_t> next;

    for (char digit : digits) {
        int idx = static_cast<int>(digit - '0');
        if (idx < 2 || idx > 9) {
            return result;
        }
        const char* letters = kT9Map[idx];
        next.clear();
        for (uint32_t state : active) {
            for (const char* ch_ptr = letters; *ch_ptr != '\0'; ++ch_ptr) {
                const uint64_t child = static_cast<uint64_t>(view_.base[state]) +
                    static_cast<uint32_t>(*ch_ptr - 'a' + 1);
                if (child < view_.state_count && view_.check[child] == state) {
                    next.push_back(static_cast<uint32_t>(child));
                }
            }
        }
        if (next.empty()) {
            return result;
        }
        std::sort(next.begin(), next.end());
        next.erase(std::unique(next.begin(), next.end()), next.end());
        active.swap(next);
    }

    std::vector<engine::DictEntry> all;
    for (uint32_t state : active) {
        const auto* terminal = FindTerminal(state);
        if (terminal == nullptr) {
            continue;
        }
        for (uint32_t idx = 0; idx < terminal->entry_count; ++idx) {
            const NdictEntryRecord& entry = view_.entries[terminal->entry_begin + idx];
            const char* word = reinterpret_cast<const char*>(
                view_.word_blob + entry.word_offset);
            std::string full_pinyin;
            ReconstructPinyin(state, full_pinyin);
            all.emplace_back(std::string(word, entry.word_length),
                             std::move(full_pinyin), entry.frequency);
            if (all.size() >= limit * 10) break;
        }
        if (all.size() >= limit * 10) break;
    }

    std::stable_sort(all.begin(), all.end(),
        [](const engine::DictEntry& a, const engine::DictEntry& b) {
            return a.frequency > b.frequency;
        });
    if (all.size() > limit) {
        all.resize(limit);
    }
    result.entries = std::move(all);
    return result;
}


} // namespace nian::input::lexicon

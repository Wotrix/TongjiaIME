#include "input/analyzer/resources.h"
#include "core/engine.h"
#include "core/session.h"
#include "input/lexicon/ndict_format.h"
#include "input/lexicon/composite_dictionary.h"
#include "input/lexicon/resource_provider.h"
#include "input/lexicon/static_dictionary.h"
#include "input/pipeline/candidate_pipeline.h"
#include "input/ranker/ranker.h"

#include <algorithm>
#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

namespace {

using nian::input::lexicon::MemoryView;
using nian::input::lexicon::NdictEntryRecord;
using nian::input::lexicon::NdictHeader;
using nian::input::lexicon::NdictJianpinRecord;
using nian::input::lexicon::NdictPrefixTopKRangeRecord;
using nian::input::lexicon::NdictSection;
using nian::input::lexicon::NdictSectionType;
using nian::input::lexicon::NdictSparseTerminalRecord;

class VectorResource final : public nian::input::lexicon::ReadOnlyResource {
public:
    explicit VectorResource(std::vector<uint8_t> bytes) : bytes_(std::move(bytes)) {}

    MemoryView view() const override {
        return MemoryView{bytes_.data(), bytes_.size()};
    }

private:
    std::vector<uint8_t> bytes_;
};

class TestResourceProvider final : public nian::input::lexicon::IResourceProvider {
public:
    void Add(std::string name, std::vector<uint8_t> bytes) {
        resources_[std::move(name)] = std::make_shared<VectorResource>(std::move(bytes));
    }

    std::shared_ptr<const nian::input::lexicon::ReadOnlyResource> Open(
        const std::string& name) const override {
        const auto found = resources_.find(name);
        return found == resources_.end() ? nullptr : found->second;
    }

private:
    std::unordered_map<std::string, std::shared_ptr<VectorResource>> resources_;
};

size_t Align8(size_t value) {
    return (value + 7U) & ~size_t{7U};
}

template <typename T>
size_t Append(std::vector<uint8_t>& bytes, const std::vector<T>& values) {
    const size_t offset = Align8(bytes.size());
    bytes.resize(offset + values.size() * sizeof(T));
    if (!values.empty()) {
        std::memcpy(bytes.data() + offset, values.data(), values.size() * sizeof(T));
    }
    return offset;
}

std::vector<uint8_t> MakeFixtureNdict() {
    constexpr size_t kStateCount = 1216;
    std::vector<uint32_t> base(kStateCount, 0);
    std::vector<uint32_t> check(kStateCount, 0);
    const auto add_edge = [&](uint32_t parent, uint32_t parent_base, char character) {
        const uint32_t child = parent_base + static_cast<uint32_t>(character - 'a' + 1);
        base[parent] = parent_base;
        check[child] = parent;
        return child;
    };

    const uint32_t ni_n = add_edge(1, 100, 'n');
    const uint32_t ni_i = add_edge(ni_n, 200, 'i');
    const uint32_t ni_h = add_edge(ni_i, 300, 'h');
    const uint32_t ni_a = add_edge(ni_h, 400, 'a');
    const uint32_t ni_o = add_edge(ni_a, 500, 'o');

    const uint32_t zg_z = add_edge(1, 100, 'z');
    const uint32_t zg_h = add_edge(zg_z, 600, 'h');
    const uint32_t zg_o = add_edge(zg_h, 700, 'o');
    const uint32_t zg_n = add_edge(zg_o, 800, 'n');
    const uint32_t zg_g = add_edge(zg_n, 900, 'g');
    const uint32_t zg_g2 = add_edge(zg_g, 1000, 'g');
    const uint32_t zg_u = add_edge(zg_g2, 1100, 'u');
    const uint32_t zg_o2 = add_edge(zg_u, 1200, 'o');

    const std::vector<NdictSparseTerminalRecord> terminal = {
        NdictSparseTerminalRecord{ni_o, 0, 2},
        NdictSparseTerminalRecord{zg_o2, 2, 1},
    };

    std::vector<NdictPrefixTopKRangeRecord> prefix_top_k(kStateCount);
    const auto set_top_k = [&prefix_top_k](uint32_t state, uint32_t begin, uint16_t count) {
        prefix_top_k[state] = NdictPrefixTopKRangeRecord{begin, count};
    };
    set_top_k(1, 0, 3);
    set_top_k(ni_n, 3, 2);
    set_top_k(ni_i, 3, 2);
    set_top_k(ni_h, 3, 2);
    set_top_k(ni_a, 3, 2);
    set_top_k(ni_o, 3, 2);
    set_top_k(zg_z, 5, 1);
    set_top_k(zg_h, 5, 1);
    set_top_k(zg_o, 5, 1);
    set_top_k(zg_n, 5, 1);
    set_top_k(zg_g, 5, 1);
    set_top_k(zg_g2, 5, 1);
    set_top_k(zg_u, 5, 1);
    set_top_k(zg_o2, 5, 1);
    const std::vector<uint32_t> prefix_top_k_entries = {0, 2, 1, 0, 1, 2};
    const std::vector<uint32_t> entry_terminal_states = {ni_o, ni_o, zg_o2};

    const std::string words = "你好你号中国";
    const std::vector<NdictEntryRecord> entries = {
        NdictEntryRecord{0, 6, 100, 0, 0},
        NdictEntryRecord{6, 6, 50, 0, 0},
        NdictEntryRecord{12, 6, 90, 0, 0},
    };
    const std::vector<NdictJianpinRecord> jianpin_index = {
        NdictJianpinRecord{0, 2, 0, 2, 5},
        NdictJianpinRecord{7, 2, 1, 9, 5},
        NdictJianpinRecord{14, 2, 2, 16, 8},
    };
    const std::string jianpin_blob = "nhnihaonhnihaozgzhongguo";

    std::vector<uint8_t> bytes(sizeof(NdictHeader) + 10 * sizeof(NdictSection), 0);
    const size_t base_offset = Append(bytes, base);
    const size_t check_offset = Append(bytes, check);
    const size_t terminal_offset = Append(bytes, terminal);
    const size_t entry_offset = Append(bytes, entries);
    const size_t word_offset = Append<uint8_t>(
        bytes,
        std::vector<uint8_t>(words.begin(), words.end()));
    const size_t prefix_top_k_range_offset = Append(bytes, prefix_top_k);
    const size_t prefix_top_k_entry_offset = Append(bytes, prefix_top_k_entries);
    const size_t entry_terminal_state_offset = Append(bytes, entry_terminal_states);
    const size_t jianpin_index_offset = Append(bytes, jianpin_index);
    const size_t jianpin_blob_offset = Append<uint8_t>(
        bytes, std::vector<uint8_t>(jianpin_blob.begin(), jianpin_blob.end()));

    const std::vector<NdictSection> sections = {
        NdictSection{NdictSectionType::DatBase, 0, base_offset,
                     base.size() * sizeof(uint32_t), base.size(), sizeof(uint32_t)},
        NdictSection{NdictSectionType::DatCheck, 0, check_offset,
                     check.size() * sizeof(uint32_t), check.size(), sizeof(uint32_t)},
        NdictSection{NdictSectionType::SparseTerminal, 0, terminal_offset,
                     terminal.size() * sizeof(NdictSparseTerminalRecord), terminal.size(),
                     sizeof(NdictSparseTerminalRecord)},
        NdictSection{NdictSectionType::Entry, 0, entry_offset,
                     entries.size() * sizeof(NdictEntryRecord), entries.size(),
                     sizeof(NdictEntryRecord)},
        NdictSection{NdictSectionType::WordBlob, 0, word_offset, words.size(),
                     words.size(), 1},
        NdictSection{NdictSectionType::PrefixTopKRange, 0, prefix_top_k_range_offset,
                     prefix_top_k.size() * sizeof(NdictPrefixTopKRangeRecord),
                     prefix_top_k.size(), sizeof(NdictPrefixTopKRangeRecord)},
        NdictSection{NdictSectionType::PrefixTopKEntry, 0, prefix_top_k_entry_offset,
                     prefix_top_k_entries.size() * sizeof(uint32_t),
                     prefix_top_k_entries.size(), sizeof(uint32_t)},
        NdictSection{NdictSectionType::EntryTerminalState, 0, entry_terminal_state_offset,
                     entry_terminal_states.size() * sizeof(uint32_t),
                     entry_terminal_states.size(), sizeof(uint32_t)},
        NdictSection{NdictSectionType::JianpinIndex, 0, jianpin_index_offset,
                     jianpin_index.size() * sizeof(NdictJianpinRecord),
                     jianpin_index.size(), sizeof(NdictJianpinRecord)},
        NdictSection{NdictSectionType::JianpinBlob, 0, jianpin_blob_offset,
                     jianpin_blob.size(), jianpin_blob.size(), 1},
    };
    std::memcpy(bytes.data() + sizeof(NdictHeader), sections.data(),
                sections.size() * sizeof(NdictSection));

    NdictHeader header = nian::input::lexicon::MakeNdictHeader(
        nian::input::lexicon::NdictDictionaryType::Core,
        entries.size(), 2, sections.size(), bytes.size());
    header.section_directory_offset = sizeof(NdictHeader);
    header.content_crc32 = nian::input::lexicon::NdictCrc32(
        bytes.data() + header.header_size, bytes.size() - header.header_size);
    std::memcpy(bytes.data(), &header, sizeof(header));
    return bytes;
}

std::shared_ptr<TestResourceProvider> MakeProvider() {
    auto provider = std::make_shared<TestResourceProvider>();
    provider->Add("fixture.ndict", MakeFixtureNdict());
    return provider;
}

} // namespace

void test_ndict_static_dictionary_exact_and_prefix() {
    auto provider = MakeProvider();
    nian::input::lexicon::StaticDictionary dictionary(provider);
    assert(dictionary.open("fixture.ndict"));
    assert(dictionary.has_prefix("ni"));
    assert(!dictionary.has_prefix("hello"));

    const auto exact = dictionary.search_exact("nihao");
    assert(exact.exact_match);
    assert(exact.entries.size() == 2);
    assert(exact.entries[0].word == "你好");
    assert(exact.entries[0].frequency == 100);

    const auto zhongguo = dictionary.search_exact("zhongguo");
    assert(zhongguo.exact_match);
    assert(zhongguo.entries.size() == 1);
    assert(zhongguo.entries[0].word == "中国");

    const auto prefix = dictionary.search_prefix("ni", 4);
    assert(prefix.entries.size() == 2);
    assert(prefix.entries[0].pinyin == "nihao");
    assert(prefix.entries[0].word == "你好");
    const auto limited_prefix = dictionary.search_prefix("ni", 1);
    assert(limited_prefix.entries.size() == 1);
    assert(limited_prefix.entries[0].word == "你好");
    std::printf("[  OK  ] ndict_static_dictionary_exact_and_prefix\n");
}

void test_ndict_static_dictionary_jianpin_lookup() {
    auto provider = MakeProvider();
    nian::input::lexicon::StaticDictionary dictionary(provider);
    assert(dictionary.open("fixture.ndict"));

    const auto result = dictionary.search_jianpin("nh", 10);
    assert(!result.exact_match);
    assert(result.entries.size() == 2);
    assert(result.entries[0].word == "你好");
    assert(result.entries[0].pinyin == "nihao");
    assert(result.entries[1].word == "你号");
    assert(dictionary.search_jianpin("zg", 10).entries[0].word == "中国");
    assert(dictionary.search_jianpin("n", 10).entries.empty());
    std::printf("[  OK  ] ndict_static_dictionary_jianpin_lookup\n");
}

void test_ndict_rejects_corrupted_header() {
    auto provider = MakeProvider();
    auto bytes = MakeFixtureNdict();
    bytes[0] = 0;
    provider->Add("corrupt.ndict", std::move(bytes));

    nian::input::lexicon::StaticDictionary dictionary(provider);
    assert(!dictionary.open("corrupt.ndict"));
    assert(!dictionary.is_open());

    bytes = MakeFixtureNdict();
    NdictHeader header{};
    std::memcpy(&header, bytes.data(), sizeof(header));
    ++header.version;
    std::memcpy(bytes.data(), &header, sizeof(header));
    provider->Add("wrong-version.ndict", std::move(bytes));
    assert(!dictionary.open("wrong-version.ndict"));

    bytes = MakeFixtureNdict();
    bytes[sizeof(NdictHeader) + sizeof(NdictSection)] ^= 0x01;
    provider->Add("bad-crc.ndict", std::move(bytes));
    assert(!dictionary.open("bad-crc.ndict"));

    bytes = MakeFixtureNdict();
    std::memcpy(&header, bytes.data(), sizeof(header));
    NdictSection section{};
    std::memcpy(&section, bytes.data() + sizeof(NdictHeader), sizeof(section));
    section.offset = bytes.size() + 1;
    std::memcpy(bytes.data() + sizeof(NdictHeader), &section, sizeof(section));
    header.content_crc32 = nian::input::lexicon::NdictCrc32(
        bytes.data() + header.header_size, bytes.size() - header.header_size);
    std::memcpy(bytes.data(), &header, sizeof(header));
    provider->Add("section-out-of-bounds.ndict", std::move(bytes));
    assert(!dictionary.open("section-out-of-bounds.ndict"));

    bytes = MakeFixtureNdict();
    std::vector<uint8_t> shifted(bytes.size() + 1, 0);
    std::memcpy(shifted.data() + 1, bytes.data(), bytes.size());
    nian::input::lexicon::NdictView loaded;
    assert(!nian::input::lexicon::NdictLoader::Load(
        MemoryView{shifted.data() + 1, bytes.size()}, loaded));
    std::printf("[  OK  ] ndict_rejects_corrupted_header\n");
}

void test_ndict_candidate_pipeline_uses_static_dictionary() {
    auto provider = MakeProvider();
    nian::input::lexicon::StaticDictionary dictionary(provider);
    assert(dictionary.open("fixture.ndict"));

    const nian::input::ranker::CandidateRanker ranker;
    nian::input::pipeline::CandidatePipeline pipeline(
        nian::input::analyzer::CreateDefaultAnalyzerResources(), dictionary, ranker);
    const auto candidates = pipeline.Process({"nihao"}, 3);
    assert(!candidates.empty());
    assert(candidates.front().word == "你好");
    std::printf("[  OK  ] ndict_candidate_pipeline_uses_static_dictionary\n");
}

void test_ndict_composite_dictionary_deduplicates() {
    auto provider = MakeProvider();
    auto core = std::make_shared<nian::input::lexicon::StaticDictionary>(provider);
    auto tech = std::make_shared<nian::input::lexicon::StaticDictionary>(provider);
    assert(core->open("fixture.ndict"));
    assert(tech->open("fixture.ndict"));

    nian::input::lexicon::CompositeDictionary dictionary({core, tech});
    const auto exact = dictionary.search_exact("nihao");
    assert(exact.entries.size() == 2);
    assert(exact.entries.front().word == "你好");
    assert(dictionary.has_prefix("zhong"));
    std::printf("[  OK  ] ndict_composite_dictionary_deduplicates\n");
}

void test_ndict_engine_uses_static_dictionary() {
    auto provider = MakeProvider();
    nian::core::EngineConfig config;
    config.enable_ai = false;
    config.enable_voice = false;
    config.dictionary_resource_provider = provider;
    config.static_dictionary_resources = {"fixture.ndict"};

    nian::core::Engine* engine = nian::core::Engine::GetInstance();
    assert(engine->Init(config) == nian::base::kOk);
    const auto exact = engine->GetDictionary()->search_exact("zhongguo");
    assert(exact.exact_match);
    assert(exact.entries.size() == 1);
    assert(exact.entries.front().word == "中国");
    nian::core::Session session(*engine);
    assert(session.Init() == nian::base::kOk);
    std::string composition;
    std::vector<nian::input::Candidate> candidates;
    for (const char character : std::string("zhongguo")) {
        assert(session.HandleKey(static_cast<uint32_t>(character), 0,
                                 composition, candidates) == nian::base::kOk);
    }
    assert(!candidates.empty());
    assert(candidates.front().text == "中国");
    engine->Shutdown();
    std::printf("[  OK  ] ndict_engine_uses_static_dictionary\n");
}

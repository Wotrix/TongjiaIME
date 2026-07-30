#include "input/language/ngram_format.h"
#include "input/language/ngram_loader.h"
#include "input/language/ngram_model.h"
#include "input/ranker/ranker.h"

#include <algorithm>
#include <cassert>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
#include <string>
#include <utility>
#include <vector>

namespace {

using nian::input::language::BigramRecord;
using nian::input::language::NgramHeader;
using nian::input::language::NgramLoader;
using nian::input::language::NgramModel;
using nian::input::language::TrigramRecord;
using nian::input::language::UnigramRecord;
using nian::input::language::VocabularyRecord;

template <typename T>
size_t append_object(std::vector<uint8_t>& output, const T& value) {
    const size_t offset = output.size();
    const auto* bytes = reinterpret_cast<const uint8_t*>(&value);
    output.insert(output.end(), bytes, bytes + sizeof(T));
    return offset;
}

void align_eight(std::vector<uint8_t>& output) {
    while (output.size() % 8 != 0) {
        output.push_back(0);
    }
}

std::vector<uint8_t> make_test_model() {
    const std::vector<std::string> words = {"中国", "人民", "北京", "喜欢"};
    std::vector<uint8_t> file(sizeof(NgramHeader), 0);
    align_eight(file);

    const uint64_t vocabulary_offset = file.size();
    std::vector<VocabularyRecord> vocabulary(words.size());
    for (const auto& record : vocabulary) {
        append_object(file, record);
    }
    align_eight(file);
    const uint64_t blob_offset = file.size();
    for (size_t index = 0; index < words.size(); ++index) {
        vocabulary[index].word_offset = file.size() - blob_offset;
        vocabulary[index].word_length = static_cast<uint32_t>(words[index].size());
        file.insert(file.end(), words[index].begin(), words[index].end());
    }
    for (size_t index = 0; index < vocabulary.size(); ++index) {
        std::memcpy(file.data() + vocabulary_offset + index * sizeof(VocabularyRecord),
                    &vocabulary[index], sizeof(VocabularyRecord));
    }

    align_eight(file);
    const uint64_t unigram_offset = file.size();
    for (const auto& record : std::vector<UnigramRecord>{{0, -0.2F}, {1, -0.4F},
                                                          {2, -1.5F}, {3, -1.0F}}) {
        append_object(file, record);
    }
    align_eight(file);
    const uint64_t bigram_offset = file.size();
    for (const auto& record : std::vector<BigramRecord>{{0, 1, -0.1F}, {2, 3, -0.2F}}) {
        append_object(file, record);
    }
    align_eight(file);
    const uint64_t trigram_offset = file.size();
    append_object(file, TrigramRecord{0, 1, 2, -0.05F});

    NgramHeader header{};
    std::memcpy(header.magic, nian::input::language::kNgramMagic,
                sizeof(header.magic));
    header.version = nian::input::language::kNgramVersion;
    header.header_size = sizeof(NgramHeader);
    header.byte_order = nian::input::language::kNgramLittleEndian;
    header.order = 3;
    header.vocabulary_count = vocabulary.size();
    header.unigram_count = 4;
    header.bigram_count = 2;
    header.trigram_count = 1;
    header.vocabulary_offset = vocabulary_offset;
    header.vocabulary_blob_offset = blob_offset;
    header.unigram_offset = unigram_offset;
    header.bigram_offset = bigram_offset;
    header.trigram_offset = trigram_offset;
    header.file_size = file.size();
    header.content_crc32 = nian::input::language::NgramCrc32(
        file.data() + header.header_size, file.size() - header.header_size);
    std::memcpy(file.data(), &header, sizeof(header));
    return file;
}

} // namespace

void test_ngram_loader_and_queries() {
    std::vector<uint8_t> file = make_test_model();
    nian::input::language::NgramView view;
    assert(NgramLoader::Load({file.data(), file.size()}, view));

    NgramModel model;
    assert(model.Load({file.data(), file.size()}));
    const float score = model.score({"中国", "人民", "北京"});
    assert(std::fabs(score - (-0.11666667F)) < 0.0001F);
    std::printf("[  OK  ] ngram_loader_and_queries\n");
}

void test_ngram_loader_rejects_invalid_version_and_crc() {
    std::vector<uint8_t> version_file = make_test_model();
    auto* header = reinterpret_cast<NgramHeader*>(version_file.data());
    ++header->version;
    nian::input::language::NgramView view;
    assert(!NgramLoader::Load({version_file.data(), version_file.size()}, view));

    std::vector<uint8_t> crc_file = make_test_model();
    crc_file.back() ^= 0xFFU;
    assert(!NgramLoader::Load({crc_file.data(), crc_file.size()}, view));

    std::vector<uint8_t> order_file = make_test_model();
    auto* order_header = reinterpret_cast<NgramHeader*>(order_file.data());
    order_header->order = 1;
    order_header->content_crc32 = nian::input::language::NgramCrc32(
        order_file.data() + order_header->header_size,
        order_file.size() - order_header->header_size);
    assert(!NgramLoader::Load({order_file.data(), order_file.size()}, view));

    std::vector<uint8_t> count_file = make_test_model();
    auto* count_header = reinterpret_cast<NgramHeader*>(count_file.data());
    --count_header->unigram_count;
    count_header->content_crc32 = nian::input::language::NgramCrc32(
        count_file.data() + count_header->header_size,
        count_file.size() - count_header->header_size);
    assert(!NgramLoader::Load({count_file.data(), count_file.size()}, view));
    std::printf("[  OK  ] ngram_loader_rejects_invalid_version_and_crc\n");
}

void test_ngram_builder_runtime_compatibility() {
    std::ifstream input(NIAN_TEST_NGRAM_BUILDER_MODEL, std::ios::binary);
    assert(input);
    const std::vector<uint8_t> file(
        (std::istreambuf_iterator<char>(input)), std::istreambuf_iterator<char>());
    assert(!file.empty());

    nian::input::language::NgramView view;
    assert(NgramLoader::Load({file.data(), file.size()}, view));
    assert(view.header->order == 3);
    assert(view.vocabulary_count == 7);
    assert(view.unigram_count == 7);
    assert(view.bigram_count == 6);
    assert(view.trigram_count == 5);

    NgramModel model;
    assert(model.Load({file.data(), file.size()}));
    const float trigram_score = model.score({"人工", "智能", "改变"});
    assert(std::fabs(trigram_score - (-0.59725314F)) < 0.0001F);

    const float backed_off_score = model.score({"软件", "人工", "智能"});
    assert(std::fabs(backed_off_score - (-1.29040039F)) < 0.0001F);
    assert(trigram_score > backed_off_score);

    std::ifstream pruned_input(NIAN_TEST_NGRAM_BUILDER_PRUNED_MODEL, std::ios::binary);
    assert(pruned_input);
    const std::vector<uint8_t> pruned_file(
        (std::istreambuf_iterator<char>(pruned_input)), std::istreambuf_iterator<char>());
    nian::input::language::NgramView pruned_view;
    assert(NgramLoader::Load({pruned_file.data(), pruned_file.size()}, pruned_view));
    assert(pruned_view.vocabulary_count == 5);
    assert(pruned_view.bigram_count == 2);
    assert(pruned_view.trigram_count == 1);
    std::printf("[  OK  ] ngram_builder_runtime_compatibility\n");
}

void test_ngram_backoff() {
    std::vector<uint8_t> file = make_test_model();
    NgramModel model;
    assert(model.Load({file.data(), file.size()}));
    const float trigram = model.score({"中国", "人民", "北京"});
    const float backed_off = model.score({"北京", "喜欢", "人民"});
    assert(trigram > backed_off);
    assert(std::isfinite(backed_off));
    std::printf("[  OK  ] ngram_backoff\n");
}

void test_ranker_language_model_ordering() {
    std::vector<uint8_t> file = make_test_model();
    NgramModel model;
    assert(model.Load({file.data(), file.size()}));

    nian::input::ranker::RankingWeights weights;
    weights.frequency = 0.0;
    weights.path = 0.0;
    weights.length = 0.0;
    weights.language = 1.0;
    nian::input::ranker::CandidateRanker ranker(&model, weights);
    nian::input::ranker::Candidate preferred(
        "北京", "bei'jing", 10, 0.0, 1, {"中国", "人民", "北京"});
    nian::input::ranker::Candidate fallback(
        "人民", "ren'min", 10, 0.0, 1, {"北京", "喜欢", "人民"});
    assert(model.score(preferred.words) > model.score(fallback.words));
    const auto preferred_score = ranker.score(preferred);
    const auto fallback_score = ranker.score(fallback);
    assert(preferred_score.total() > fallback_score.total());
    const auto ranked = ranker.rank({preferred, fallback});
    assert(ranked.size() == 2);
    assert(ranked.front().word == "北京");
    assert(ranked.front().language_score > ranked.back().language_score);

    nian::input::language::LanguageContext context;
    context.preceding_words = {"中国", "人民"};
    nian::input::ranker::Candidate next_word(
        "北京", "bei'jing", 10, 0.0, 1, {"北京"});
    const auto contextual_score = ranker.score(next_word, context);
    assert(contextual_score.language_model_score > 0.0);
    assert(contextual_score.language_model_score <= 1.0);
    std::printf("[  OK  ] ranker_language_model_ordering\n");
}

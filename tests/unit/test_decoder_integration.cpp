// Analyzer/CandidateGenerator to legacy Decoder integration tests.

#include "input/analyzer/analyzer.h"
#include "input/analyzer/resources.h"
#include "input/candidate/candidate_generator.h"
#include "input/decoder/decoder_adapter.h"
#include "input/lexicon/dictionary.h"
#include "input/lexicon/word_entry.h"
#include "input/ranker/ranker.h"

#include <algorithm>
#include <cassert>
#include <cstdio>
#include <string>
#include <string_view>
#include <vector>

namespace {

using nian::input::analyzer::AnalyzerConfig;
using nian::input::analyzer::CreateDefaultAnalyzerResources;
using nian::input::analyzer::InputSnapshot;
using nian::input::analyzer::NianAnalyzer;
using nian::input::candidate::Candidate;
using nian::input::candidate::CandidateInputType;
using nian::input::candidate::CandidateList;
using nian::input::candidate::GenerateCandidates;
using nian::input::decoder::CandidatePool;
using nian::input::decoder::DecoderAdapter;
using nian::input::lexicon::LexiconDict;
using nian::input::lexicon::WordEntry;
using nian::input::ranker::CandidateRanker;

LexiconDict OpenLexicon() {
    LexiconDict lexicon;
    assert(lexicon.open(""));
    return lexicon;
}

struct PipelineOutput {
    CandidatePool pool;
    CandidateList candidates;
};

PipelineOutput RunPipeline(
    std::string_view input,
    const LexiconDict& lexicon,
    size_t top_k,
    bool enable_fuzzy = true) {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);
    AnalyzerConfig analyzer_config;
    analyzer_config.enable_fuzzy = enable_fuzzy;
    const auto analysis = analyzer.Analyze(InputSnapshot{input}, analyzer_config);
    const auto generated = GenerateCandidates(analysis, lexicon);

    const CandidateRanker ranker;
    const DecoderAdapter adapter(ranker);
    PipelineOutput output;
    output.pool = adapter.BuildPool(analysis, generated);
    output.candidates = adapter.Decode(analysis, output.pool, top_k);
    return output;
}

const Candidate* FindWord(
    const CandidateList& candidates,
    std::string_view word) {
    const auto found = std::find_if(
        candidates.begin(), candidates.end(),
        [word](const Candidate& candidate) {
            return candidate.word == word;
        });
    return found == candidates.end() ? nullptr : &*found;
}

} // namespace

void test_decoder_integration_nihao_pipeline() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));

    const auto output = RunPipeline("nihao", lexicon, 5, false);

    assert(!output.pool.candidates.empty());
    assert(output.pool.input_length == 5);
    assert(!output.candidates.empty());
    assert(output.candidates.front().word == "你好");
    assert(output.candidates.front().pinyin == "nihao");
    assert(output.candidates.front().start_position == 0);
    assert(output.candidates.front().end_position == 5);
    assert(output.candidates.front().input_type == CandidateInputType::Exact);
    assert(output.candidates.front().decoder_score > 0.0);
    std::printf("[  OK  ] decoder_integration_nihao_pipeline\n");
}

void test_decoder_integration_zhongguo_pipeline() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("中国", {"zhong", "guo"}, 90000));

    const auto output = RunPipeline("zhongguo", lexicon, 5, false);

    assert(!output.candidates.empty());
    assert(output.candidates.front().word == "中国");
    assert(output.candidates.front().frequency == 90000);
    assert(output.candidates.front().cost == 0.0f);
    std::printf("[  OK  ] decoder_integration_zhongguo_pipeline\n");
}

void test_decoder_integration_multi_span_combination() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));
    lexicon.trie().insert(WordEntry("中国", {"zhong", "guo"}, 90000));

    const auto output = RunPipeline("nihaozhongguo", lexicon, 5, false);

    assert(!output.candidates.empty());
    assert(output.candidates.front().word == "你好中国");
    assert(output.candidates.front().pinyin == "nihaozhongguo");
    assert(output.candidates.front().start_position == 0);
    assert(output.candidates.front().end_position == 13);
    std::printf("[  OK  ] decoder_integration_multi_span_combination\n");
}

void test_decoder_integration_multiple_candidate_ranking() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("西安", {"xi", "an"}, 1000));
    lexicon.trie().insert(WordEntry("先", {"xian"}, 900));
    lexicon.trie().insert(WordEntry("线", {"xian"}, 800));

    const auto output = RunPipeline("xian", lexicon, 5, false);

    assert(output.candidates.size() == 3);
    assert(output.candidates[0].word == "西安");
    assert(FindWord(output.candidates, "先") != nullptr);
    assert(FindWord(output.candidates, "线") != nullptr);
    assert(output.candidates[0].score >= output.candidates[1].score);
    assert(output.candidates[1].score >= output.candidates[2].score);
    std::printf("[  OK  ] decoder_integration_multiple_candidate_ranking\n");
}

void test_decoder_integration_fuzzy_candidate() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("宗国", {"zong", "guo"}, 90000));
    lexicon.trie().insert(WordEntry("中国", {"zhong", "guo"}, 90000));

    const auto fuzzy_output = RunPipeline("zongguo", lexicon, 5, true);
    const Candidate* exact = FindWord(fuzzy_output.candidates, "宗国");
    const Candidate* fuzzy = FindWord(fuzzy_output.candidates, "中国");
    assert(exact != nullptr);
    assert(fuzzy != nullptr);
    assert(fuzzy_output.candidates.front().word == "宗国");
    assert(exact->input_type == CandidateInputType::Exact);
    assert(fuzzy->input_type == CandidateInputType::Fuzzy);
    assert(exact->cost < fuzzy->cost);
    assert(exact->decoder_score > fuzzy->decoder_score);

    const auto exact_output = RunPipeline("zhongguo", lexicon, 5, true);
    const Candidate* exact_china = FindWord(exact_output.candidates, "中国");
    assert(exact_china != nullptr);
    assert(exact_china->decoder_score > fuzzy->decoder_score);
    std::printf("[  OK  ] decoder_integration_fuzzy_candidate\n");
}

void test_decoder_integration_top_k() {
    auto lexicon = OpenLexicon();
    for (uint32_t index = 0; index < 12; ++index) {
        lexicon.trie().insert(WordEntry(
            "候选" + std::to_string(index),
            {"ni", "hao"},
            1000 - index));
    }

    const auto top_one = RunPipeline("nihao", lexicon, 1, false);
    const auto top_five = RunPipeline("nihao", lexicon, 5, false);
    const auto top_ten = RunPipeline("nihao", lexicon, 10, false);

    assert(top_one.candidates.size() == 1);
    assert(top_five.candidates.size() == 5);
    assert(top_ten.candidates.size() == 10);
    assert(top_one.candidates.front().word == top_five.candidates.front().word);
    assert(top_one.candidates.front().word == top_ten.candidates.front().word);
    std::printf("[  OK  ] decoder_integration_top_k\n");
}

void test_decoder_integration_deterministic() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));
    lexicon.trie().insert(WordEntry("尼浩", {"ni", "hao"}, 100));
    lexicon.trie().insert(WordEntry("泥蒿", {"ni", "hao"}, 100));

    const auto first = RunPipeline("nihao", lexicon, 10, false);
    const auto second = RunPipeline("nihao", lexicon, 10, false);

    assert(first.candidates.size() == second.candidates.size());
    for (size_t index = 0; index < first.candidates.size(); ++index) {
        const auto& lhs = first.candidates[index];
        const auto& rhs = second.candidates[index];
        assert(lhs.word == rhs.word);
        assert(lhs.pinyin == rhs.pinyin);
        assert(lhs.frequency == rhs.frequency);
        assert(lhs.cost == rhs.cost);
        assert(lhs.decoder_score == rhs.decoder_score);
        assert(lhs.score == rhs.score);
    }
    std::printf("[  OK  ] decoder_integration_deterministic\n");
}

void test_decoder_integration_empty_input() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));

    const auto output = RunPipeline("", lexicon, 5, false);

    assert(output.pool.input_length == 0);
    assert(output.pool.candidates.empty());
    assert(output.candidates.empty());
    std::printf("[  OK  ] decoder_integration_empty_input\n");
}

void test_decoder_integration_unknown_input() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));

    const auto output = RunPipeline("xyz", lexicon, 5, true);

    assert(output.pool.candidates.empty());
    assert(output.candidates.empty());
    std::printf("[  OK  ] decoder_integration_unknown_input\n");
}

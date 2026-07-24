// NianAnalyzer candidate generation layer tests.

#include "input/analyzer/analyzer.h"
#include "input/analyzer/resources.h"
#include "input/candidate/candidate.h"
#include "input/candidate/candidate_generator.h"
#include "input/lexicon/dictionary.h"
#include "input/lexicon/word_entry.h"

#include <cassert>
#include <cstdio>
#include <map>
#include <string>
#include <string_view>

namespace {

using nian::input::analyzer::AnalyzerConfig;
using nian::input::analyzer::CreateDefaultAnalyzerResources;
using nian::input::analyzer::InputSnapshot;
using nian::input::analyzer::NianAnalyzer;
using nian::input::candidate::Candidate;
using nian::input::candidate::CandidateGeneratorConfig;
using nian::input::candidate::CandidateList;
using nian::input::candidate::GenerateCandidates;
using nian::input::lexicon::LexiconDict;
using nian::input::lexicon::WordEntry;

nian::input::analyzer::AnalysisResult Analyze(
    std::string_view input,
    bool enable_fuzzy = false) {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);
    AnalyzerConfig config;
    config.enable_fuzzy = enable_fuzzy;
    return analyzer.Analyze(InputSnapshot{input}, config);
}

const Candidate* FindCandidate(
    const CandidateList& candidates,
    std::string_view word,
    size_t start,
    size_t end) {
    for (const auto& candidate : candidates) {
        if (candidate.word == word && candidate.start_position == start &&
            candidate.end_position == end) {
            return &candidate;
        }
    }
    return nullptr;
}

LexiconDict OpenLexicon() {
    LexiconDict lexicon;
    assert(lexicon.open(""));
    return lexicon;
}

} // namespace

void test_candidate_generator_nihao_span_lookup() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));
    lexicon.trie().insert(WordEntry("你", {"ni"}, 10000));
    lexicon.trie().insert(WordEntry("好", {"hao"}, 9000));

    const auto result = Analyze("nihao");
    const auto candidates = GenerateCandidates(result, lexicon);

    const Candidate* nihao = FindCandidate(candidates, "你好", 0, 5);
    const Candidate* ni = FindCandidate(candidates, "你", 0, 2);
    const Candidate* hao = FindCandidate(candidates, "好", 2, 5);
    assert(nihao != nullptr);
    assert(ni != nullptr);
    assert(hao != nullptr);
    assert(nihao->pinyin == "nihao");
    assert(nihao->frequency == 100000);
    assert(nihao->cost == 0.0f);
    assert(nihao->source_tag.has_value());
    assert(*nihao->source_tag == "lexicon");
    printf("[  OK  ] candidate_generator_nihao_span_lookup\n");
}

void test_candidate_generator_zhongguo() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("中国", {"zhong", "guo"}, 90000));

    const auto result = Analyze("zhongguo");
    const auto candidates = GenerateCandidates(result, lexicon);
    const Candidate* china = FindCandidate(candidates, "中国", 0, 8);

    assert(china != nullptr);
    assert(china->pinyin == "zhongguo");
    assert(china->frequency == 90000);
    assert(china->cost == 0.0f);
    printf("[  OK  ] candidate_generator_zhongguo\n");
}

void test_candidate_generator_multiple_candidates() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));
    lexicon.trie().insert(WordEntry("尼浩", {"ni", "hao"}, 50));
    lexicon.trie().insert(WordEntry("泥蒿", {"ni", "hao"}, 30));

    CandidateGeneratorConfig config;
    config.max_words_per_span = 2;
    const auto candidates = GenerateCandidates(Analyze("nihao"), lexicon, config);

    assert(candidates.size() == 2);
    assert(candidates[0].word == "你好");
    assert(candidates[1].word == "尼浩");
    assert(candidates[0].start_position == 0);
    assert(candidates[0].end_position == 5);
    printf("[  OK  ] candidate_generator_multiple_candidates\n");
}

void test_candidate_generator_unknown_pinyin() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));

    const auto candidates = GenerateCandidates(Analyze("xyz"), lexicon);
    assert(candidates.empty());
    printf("[  OK  ] candidate_generator_unknown_pinyin\n");
}

void test_candidate_generator_frequency_ordering() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("低频", {"ni", "hao"}, 100));
    lexicon.trie().insert(WordEntry("高频", {"ni", "hao"}, 300));
    lexicon.trie().insert(WordEntry("中频", {"ni", "hao"}, 200));

    const auto candidates = GenerateCandidates(Analyze("nihao"), lexicon);
    assert(candidates.size() == 3);
    assert(candidates[0].word == "高频");
    assert(candidates[0].frequency == 300);
    assert(candidates[1].word == "中频");
    assert(candidates[1].frequency == 200);
    assert(candidates[2].word == "低频");
    assert(candidates[2].frequency == 100);
    printf("[  OK  ] candidate_generator_frequency_ordering\n");
}

void test_candidate_generator_deterministic_tie() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("B", {"ni", "hao"}, 100));
    lexicon.trie().insert(WordEntry("A", {"ni", "hao"}, 100));

    CandidateGeneratorConfig config;
    config.max_words_per_span = 1;
    const auto first = GenerateCandidates(Analyze("nihao"), lexicon, config);
    const auto second = GenerateCandidates(Analyze("nihao"), lexicon, config);
    assert(first.size() == 1);
    assert(second.size() == 1);
    assert(first[0].word == "A");
    assert(second[0].word == first[0].word);
    printf("[  OK  ] candidate_generator_deterministic_tie\n");
}
void test_candidate_generator_fuzzy_cost() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("中国", {"zhong", "guo"}, 90000));

    const auto candidates = GenerateCandidates(Analyze("zongguo", true), lexicon);
    const Candidate* china = FindCandidate(candidates, "中国", 0, 7);
    assert(china != nullptr);
    assert(china->pinyin == "zhongguo");
    assert(china->cost > 0.0f);
    printf("[  OK  ] candidate_generator_fuzzy_cost\n");
}
void test_candidate_generator_long_input_pruning() {
    auto lexicon = OpenLexicon();
    lexicon.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));
    lexicon.trie().insert(WordEntry("你", {"ni"}, 10000));
    lexicon.trie().insert(WordEntry("好", {"hao"}, 9000));

    std::string input;
    for (size_t index = 0; index < 80; ++index) {
        input += "nihao";
    }

    CandidateGeneratorConfig config;
    config.max_candidates = 7;
    config.max_words_per_span = 1;
    const auto first = GenerateCandidates(Analyze(input), lexicon, config);
    const auto second = GenerateCandidates(Analyze(input), lexicon, config);

    assert(first.size() == config.max_candidates);
    assert(second.size() == first.size());
    std::map<std::pair<size_t, size_t>, size_t> words_per_span;
    for (size_t index = 0; index < first.size(); ++index) {
        const auto& candidate = first[index];
        ++words_per_span[{candidate.start_position, candidate.end_position}];
        assert(candidate.word == second[index].word);
        assert(candidate.pinyin == second[index].pinyin);
        assert(candidate.frequency == second[index].frequency);
        assert(candidate.start_position == second[index].start_position);
        assert(candidate.end_position == second[index].end_position);
        assert(candidate.cost == second[index].cost);
    }
    for (const auto& [span, count] : words_per_span) {
        (void)span;
        assert(count <= config.max_words_per_span);
    }
    printf("[  OK  ] candidate_generator_long_input_pruning\n");
}

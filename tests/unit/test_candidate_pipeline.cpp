#include "input/analyzer/resources.h"
#include "input/lexicon/dictionary.h"
#include "input/lexicon/word_entry.h"
#include "input/pipeline/candidate_pipeline.h"
#include "input/ranker/ranker.h"

#include <cassert>
#include <cstdio>

void test_candidate_pipeline_nihao() {
    nian::input::lexicon::LexiconDict dictionary;
    assert(dictionary.open(""));
    dictionary.trie().insert(
        nian::input::lexicon::WordEntry("你好", {"ni", "hao"}, 100000));

    const nian::input::ranker::CandidateRanker ranker;
    nian::input::pipeline::CandidatePipeline pipeline(
        nian::input::analyzer::CreateDefaultAnalyzerResources(), dictionary, ranker);
    const auto result = pipeline.Process({"nihao"}, 5);

    assert(!result.empty());
    assert(result.front().word == "你好");
    std::printf("[  OK  ] candidate_pipeline_nihao\n");
}

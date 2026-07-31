// nian-ime-core/tests/unit/test_userdict.cpp
// User dictionary learning and ranker integration tests

#include "input/userdict/user_dictionary.h"
#include "input/ranker/ranker.h"

#include <cassert>
#include <cstdint>
#include <cstdio>
#include <limits>
#include <type_traits>
#include <vector>

using nian::input::userdict::UserDictionary;
using nian::input::ranker::Candidate;
using nian::input::ranker::CandidateRanker;
using nian::input::ranker::RankingWeights;

static_assert(!std::is_constructible_v<CandidateRanker, UserDictionary&&>);

void test_userdict_new_word_learning() {
    uint64_t now = 1000;
    UserDictionary dictionary([&now]() { return now; });

    assert(dictionary.get_frequency("NianIME") == 0);

    dictionary.learn("NianIME", "nianime");

    assert(dictionary.get_frequency("NianIME") == 1);
    const auto entry = dictionary.get_entry("NianIME");
    assert(entry.has_value());
    assert(entry->word == "NianIME");
    assert(entry->pinyin == "nianime");
    assert(entry->usage_count == 1);
    assert(entry->last_used_timestamp == 1000);
    std::printf("[  OK  ] userdict_new_word_learning\n");
}

void test_userdict_repeated_learning() {
    uint64_t now = 2000;
    UserDictionary dictionary([&now]() { return now; });

    for (uint32_t count = 0; count < 10; ++count) {
        now += 100;
        dictionary.learn("NianIME", "nian-ime");
    }

    assert(dictionary.get_frequency("NianIME") == 10);
    const auto entry = dictionary.get_entry("NianIME");
    assert(entry.has_value());
    assert(entry->pinyin == "nian-ime");
    assert(entry->usage_count == 10);
    assert(entry->last_used_timestamp == 3000);
    std::printf("[  OK  ] userdict_repeated_learning\n");
}

void test_userdict_repeated_selection_improves_ranking() {
    UserDictionary dictionary;
    CandidateRanker ranker(&dictionary);
    const std::vector<Candidate> candidates = {
        Candidate{"static-high", "static", 100},
        Candidate{"learned", "learned", 10},
    };

    dictionary.learn("learned", "learned");
    auto ranked = ranker.rank(candidates);
    assert(ranked.front().word == "static-high");

    for (uint32_t count = 1; count < 10; ++count) {
        dictionary.learn("learned", "learned");
    }

    ranked = ranker.rank(candidates);
    assert(ranked.front().word == "learned");
    assert(ranked.front().user_frequency == 10);
    std::printf("[  OK  ] userdict_repeated_selection_improves_ranking\n");
}

void test_userdict_ranker_integration() {
    UserDictionary dictionary;
    dictionary.learn("preferred", "preferred");

    CandidateRanker ranker(&dictionary);
    const std::vector<Candidate> candidates = {
        Candidate{"original-first", "same", 50},
        Candidate{"preferred", "same", 50},
    };

    auto ranked = ranker.rank(candidates);
    assert(ranked.front().word == "original-first");

    dictionary.learn("preferred", "preferred");
    ranked = ranker.rank(candidates);

    assert(ranked.front().word == "preferred");
    assert(ranked.front().user_frequency == 2);
    std::printf("[  OK  ] userdict_ranker_integration\n");
}

void test_userdict_empty_does_not_change_ranking() {
    UserDictionary dictionary;
    CandidateRanker baseline_ranker;
    CandidateRanker user_ranker(&dictionary);
    const std::vector<Candidate> candidates = {
        Candidate{"A", "a", 100},
        Candidate{"B", "b", 10},
    };

    const auto baseline = baseline_ranker.rank(candidates);
    const auto with_empty_userdict = user_ranker.rank(candidates);

    assert(baseline.size() == with_empty_userdict.size());
    assert(baseline[0].word == with_empty_userdict[0].word);
    assert(baseline[1].word == with_empty_userdict[1].word);
    assert(baseline[0].score == with_empty_userdict[0].score);
    assert(baseline[1].score == with_empty_userdict[1].score);
    std::printf("[  OK  ] userdict_empty_does_not_change_ranking\n");
}

void test_userdict_bonus_requires_injection() {
    Candidate without_learning{"candidate", "candidate", 50};
    Candidate with_untrusted_metadata = without_learning;
    with_untrusted_metadata.user_frequency = 100;

    CandidateRanker ranker;
    const auto baseline = ranker.rank({without_learning});
    const auto without_injection = ranker.rank({with_untrusted_metadata});

    assert(baseline.front().score == without_injection.front().score);
    assert(without_injection.front().user_frequency == 0);
    std::printf("[  OK  ] userdict_bonus_requires_injection\n");
}

void test_userdict_rejects_invalid_learning() {
    UserDictionary dictionary;

    dictionary.learn("", "empty");
    dictionary.learn("word", "");
    assert(dictionary.get_frequency("") == 0);
    assert(dictionary.get_frequency("word") == 0);

    dictionary.learn("word", "valid");
    dictionary.learn("word", "");

    const auto entry = dictionary.get_entry("word");
    assert(entry.has_value());
    assert(entry->usage_count == 1);
    assert(entry->pinyin == "valid");
    std::printf("[  OK  ] userdict_rejects_invalid_learning\n");
}

void test_userdict_bonus_is_bounded_and_nonnegative() {
    UserDictionary dictionary;
    for (uint32_t count = 0; count < 100; ++count) {
        dictionary.learn("candidate", "candidate");
    }

    const Candidate candidate{"candidate", "candidate", 1};
    CandidateRanker ranker(&dictionary);
    assert(ranker.score(candidate).user_frequency_bonus == 1.0);

    RankingWeights invalid_weights;
    invalid_weights.user_frequency = -2.0;
    invalid_weights.max_user_frequency_bonus = -6.0;
    CandidateRanker invalid_ranker(&dictionary, invalid_weights);
    assert(invalid_ranker.score(candidate).user_frequency_bonus == 0.0);

    RankingWeights infinite_weight;
    infinite_weight.user_frequency = std::numeric_limits<double>::infinity();
    CandidateRanker infinite_weight_ranker(&dictionary, infinite_weight);
    assert(infinite_weight_ranker.score(candidate).user_frequency_bonus == 0.0);

    RankingWeights infinite_maximum;
    infinite_maximum.max_user_frequency_bonus =
        std::numeric_limits<double>::infinity();
    CandidateRanker infinite_maximum_ranker(&dictionary, infinite_maximum);
    assert(infinite_maximum_ranker.score(candidate).user_frequency_bonus == 0.0);

    RankingWeights nan_weight;
    nan_weight.user_frequency = std::numeric_limits<double>::quiet_NaN();
    CandidateRanker nan_weight_ranker(&dictionary, nan_weight);
    assert(nan_weight_ranker.score(candidate).user_frequency_bonus == 0.0);
    std::printf("[  OK  ] userdict_bonus_is_bounded_and_nonnegative\n");
}

import math

import pytest

from tools.ngram_builder.counter import CountSet
from tools.ngram_builder.probability import calculate_probabilities, select_vocabulary


def test_select_vocabulary_uses_count_then_utf8_tie_breaking():
    counts = {"乙": 2, "甲": 2, "丙": 1}
    expected_first = min(("乙", "甲"), key=lambda word: word.encode("utf-8"))

    assert select_vocabulary(counts, min_count=2, max_vocabulary=1) == (expected_first,)


def test_select_vocabulary_returns_word_id_order_after_frequency_cap():
    selected = select_vocabulary({"中": 5, "A": 3, "文": 4}, min_count=1, max_vocabulary=2)

    assert selected == tuple(sorted(("中", "文"), key=lambda word: word.encode("utf-8")))


def test_calculate_sparse_mle_probabilities():
    counts = CountSet(
        unigram={"人工": 2, "智能": 1},
        bigram={("人工", "智能"): 2},
        trigram={("人工", "智能", "人工"): 1},
        sentence_count=1,
        token_count=3,
    )

    tables = calculate_probabilities(counts, order=3)

    assert tables.unigram["人工"] == pytest.approx(math.log(2 / 3))
    assert tables.bigram[("人工", "智能")] == pytest.approx(math.log(2 / 2))
    assert tables.trigram[("人工", "智能", "人工")] == pytest.approx(math.log(1 / 2))
    assert all(math.isfinite(value) and value <= 0.0 for value in tables.all_values())


def test_ngram_thresholds_do_not_renormalize_remaining_entries():
    counts = CountSet(
        unigram={"甲": 4, "乙": 2, "丙": 2},
        bigram={("甲", "乙"): 3, ("甲", "丙"): 1},
        trigram={("甲", "乙", "甲"): 2, ("甲", "乙", "丙"): 1},
        sentence_count=2,
        token_count=8,
    )

    tables = calculate_probabilities(
        counts,
        order=3,
        min_bigram_count=2,
        min_trigram_count=2,
    )

    assert ("甲", "丙") not in tables.bigram
    assert tables.bigram[("甲", "乙")] == pytest.approx(math.log(3 / 4))
    assert ("甲", "乙", "丙") not in tables.trigram
    assert tables.trigram[("甲", "乙", "甲")] == pytest.approx(math.log(2 / 3))


def test_order_omits_higher_order_tables():
    counts = CountSet(
        unigram={"甲": 1},
        bigram={("甲", "甲"): 1},
        trigram={("甲", "甲", "甲"): 1},
        sentence_count=1,
        token_count=1,
    )

    tables = calculate_probabilities(counts, order=1)

    assert tables.bigram == {}
    assert tables.trigram == {}


def test_probability_calculation_rejects_empty_counts():
    counts = CountSet({}, {}, {}, sentence_count=0, token_count=0)

    with pytest.raises(ValueError, match="no retained tokens"):
        calculate_probabilities(counts, order=3)

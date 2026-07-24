from __future__ import annotations

import pytest

from merge_policy import merge_source_entries
from sources import SourceEntry


def test_same_source_duplicate_keeps_highest_frequency() -> None:
    entries = [
        SourceEntry("中国", 10, "rime", "common"),
        SourceEntry("中国", 30, "rime", "common"),
        SourceEntry("中国", 20, "rime", "common"),
    ]

    assert merge_source_entries(entries) == [
        SourceEntry("中国", 30, "rime", "common")
    ]


def test_cross_source_duplicate_sums_frequency_and_keeps_sources() -> None:
    entries = [
        SourceEntry("人工智能", 50000, "rime", "common"),
        SourceEntry("人工智能", 10000, "jieba", "common"),
        SourceEntry("人工智能", 9000, "thuocl", "tech"),
    ]

    assert merge_source_entries(entries) == [
        SourceEntry("人工智能", 69000, "jieba+rime+thuocl", "tech")
    ]


def test_same_source_max_is_applied_before_cross_source_sum() -> None:
    entries = [
        SourceEntry("中文", 10, "rime", "common"),
        SourceEntry("中文", 30, "rime", "common"),
        SourceEntry("中文", 7, "jieba", "common"),
        SourceEntry("中文", 5, "jieba", "common"),
    ]

    assert merge_source_entries(entries) == [
        SourceEntry("中文", 37, "jieba+rime", "common")
    ]


def test_merge_output_order_is_deterministic() -> None:
    entries = [
        SourceEntry("乙", 2, "rime", "common"),
        SourceEntry("甲", 1, "rime", "common"),
    ]

    words = [entry.word for entry in merge_source_entries(entries)]
    assert words == sorted(words)
    assert merge_source_entries(reversed(entries)) == merge_source_entries(entries)


def test_same_source_equal_frequency_prefers_specific_tag() -> None:
    entries = [
        SourceEntry("人工智能", 100, "rime", "common"),
        SourceEntry("人工智能", 100, "rime", "tech"),
    ]

    assert merge_source_entries(entries) == [
        SourceEntry("人工智能", 100, "rime", "tech")
    ]


def test_cross_source_frequency_sum_rejects_uint32_overflow() -> None:
    entries = [
        SourceEntry("中国", 4_294_967_295, "rime", "common"),
        SourceEntry("中国", 1, "jieba", "common"),
    ]

    with pytest.raises(ValueError, match="uint32"):
        merge_source_entries(entries)

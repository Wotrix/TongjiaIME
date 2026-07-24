from __future__ import annotations

from cleaner import (
    SkippedRecord,
    is_chinese_word,
    is_valid_pinyin,
    parse_positive_frequency,
)


def test_chinese_word_filter_accepts_basic_and_extension_a_characters() -> None:
    assert is_chinese_word("中国")
    assert is_chinese_word("㐀")


def test_chinese_word_filter_rejects_empty_latin_digits_spaces_and_punctuation() -> None:
    for value in ("", "AI", "中国2", "人工 智能", "你好！", "中国-AI"):
        assert not is_chinese_word(value)


def test_positive_frequency_parser_is_strict() -> None:
    assert parse_positive_frequency("123") == 123
    assert parse_positive_frequency(" 42 ") == 42
    assert parse_positive_frequency("4294967295") == 4294967295
    for value in ("", "0", "-1", "+1", "1.5", "12x", "4294967296"):
        assert parse_positive_frequency(value) is None


def test_pinyin_validation_requires_lowercase_ascii_and_matching_count() -> None:
    assert is_valid_pinyin(("zhong", "guo"), expected_count=2)
    assert is_valid_pinyin(("nv",), expected_count=1)
    assert not is_valid_pinyin(("zhong",), expected_count=2)
    assert not is_valid_pinyin(("Zhong", "guo"), expected_count=2)
    assert not is_valid_pinyin(("nü",), expected_count=1)
    assert not is_valid_pinyin(("ni3",), expected_count=1)
    assert not is_valid_pinyin(("",), expected_count=1)


def test_skipped_record_serializes_as_five_tsv_columns() -> None:
    record = SkippedRecord("core", "seed", 7, "坏\t数据", "invalid word\nvalue")
    assert record.to_tsv_row() == "core\tseed\t7\t坏 数据\tinvalid word value"

import pytest

from tools.ngram_builder.cleaner import clean_line


def test_clean_line_normalizes_nfkc_and_edge_punctuation():
    result = clean_line("ＡＩ 人工，")

    assert result.text == "AI 人工"
    assert result.changed
    assert result.discarded_tokens == 0


def test_clean_line_removes_bom_and_collapses_unicode_whitespace():
    result = clean_line("\ufeff人工\u3000\t智能")

    assert result.text == "人工 智能"
    assert result.changed


def test_clean_line_discards_punctuation_only_tokens():
    result = clean_line("人工 …… 智能")

    assert result.text == "人工 智能"
    assert result.discarded_tokens == 1


def test_clean_line_preserves_programming_tokens_and_case():
    result = clean_line("C++ C# Nian-IME")

    assert result.text == "C++ C# Nian-IME"
    assert not result.changed


def test_clean_line_rejects_control_characters():
    with pytest.raises(ValueError, match="control character"):
        clean_line("人工\x00智能")


def test_clean_line_discards_unicode_symbol_only_tokens():
    result = clean_line("人工 $ ※ 😀 C++")
    assert result.text == "人工 C++"
    assert result.discarded_tokens == 3


def test_bom_stripping_can_be_disabled_after_first_file_line():
    result = clean_line("\ufeff人工", strip_bom=False)
    assert result.text == "\ufeff人工"

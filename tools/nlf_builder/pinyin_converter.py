"""Chinese-to-pinyin conversion for offline dictionary generation."""

from __future__ import annotations

from pypinyin import Style, lazy_pinyin

from cleaner import is_chinese_word, is_valid_pinyin


def _normalize_syllable(syllable: str) -> str:
    return syllable.lower().replace("u:", "v").replace("ü", "v")


def to_pinyin_syllables(word: str) -> tuple[str, ...]:
    """Convert a Chinese word to lowercase, tone-free ASCII pinyin syllables."""

    if not is_chinese_word(word):
        raise ValueError("word must contain only Chinese characters")

    syllables = tuple(
        _normalize_syllable(syllable)
        for syllable in lazy_pinyin(word, style=Style.NORMAL, strict=True)
    )
    if not is_valid_pinyin(syllables, expected_count=len(word)):
        raise ValueError(f"could not generate valid ASCII pinyin for Chinese word: {word}")
    return syllables


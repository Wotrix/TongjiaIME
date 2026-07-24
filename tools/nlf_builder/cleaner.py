"""Validation helpers shared by the offline NLF builder."""

from __future__ import annotations

from dataclasses import dataclass
import re
from typing import Sequence


_CHINESE_WORD_RE = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff]+\Z")
_PINYIN_SYLLABLE_RE = re.compile(r"[a-z]+\Z")
_POSITIVE_INTEGER_RE = re.compile(r"[1-9][0-9]*\Z")
_UINT32_MAX = 4_294_967_295


def is_chinese_word(word: str) -> bool:
    """Return whether *word* consists only of supported Chinese characters."""

    return bool(word and _CHINESE_WORD_RE.fullmatch(word))


def is_valid_pinyin(syllables: Sequence[str], expected_count: int) -> bool:
    """Validate lowercase ASCII pinyin and its one-syllable-per-character shape."""

    return (
        expected_count > 0
        and len(syllables) == expected_count
        and all(_PINYIN_SYLLABLE_RE.fullmatch(syllable) for syllable in syllables)
    )


def parse_positive_frequency(value: str) -> int | None:
    """Parse an unsigned, non-zero decimal frequency without accepting signs."""

    normalized = value.strip()
    if not _POSITIVE_INTEGER_RE.fullmatch(normalized):
        return None
    frequency = int(normalized)
    return frequency if frequency <= _UINT32_MAX else None


def _sanitize_tsv_field(value: str) -> str:
    return value.replace("\t", " ").replace("\r", " ").replace("\n", " ")


@dataclass(frozen=True, slots=True)
class SkippedRecord:
    """One rejected source row and the deterministic reason for rejection."""

    dataset: str
    source: str
    line_number: int
    raw_line: str
    reason: str

    def to_tsv_row(self) -> str:
        return "\t".join(
            (
                _sanitize_tsv_field(self.dataset),
                _sanitize_tsv_field(self.source),
                str(self.line_number),
                _sanitize_tsv_field(self.raw_line),
                _sanitize_tsv_field(self.reason),
            )
        )

"""Deterministic Jieba segmentation for offline N-gram training."""

from __future__ import annotations

import unicodedata
from dataclasses import dataclass
from pathlib import Path
from typing import Sequence

import jieba


@dataclass(frozen=True)
class SegmenterConfig:
    dictionary_paths: tuple[Path, ...]
    maximum_user_words: int = 500_000


def _row_error(path: Path, line_number: int, message: str) -> ValueError:
    return ValueError(f"{path}:{line_number}: {message}")


def load_nian_words(paths: Sequence[Path], maximum: int) -> list[tuple[str, int]]:
    """Return words sorted by descending frequency then UTF-8 bytes."""

    if maximum < 0:
        raise ValueError("maximum user words cannot be negative")

    merged: dict[str, int] = {}
    for path in paths:
        with path.open("r", encoding="utf-8", errors="strict") as stream:
            for line_number, raw_line in enumerate(stream, start=1):
                line = raw_line.strip()
                if not line or line.startswith("#"):
                    continue

                fields = line.split()
                if len(fields) < 3:
                    raise _row_error(path, line_number, "expected word, pinyin, and frequency")
                word = fields[0]
                if not word or len(word) > 128:
                    raise _row_error(path, line_number, "word length must be between 1 and 128 code points")
                if any(unicodedata.category(character).startswith("C") for character in word):
                    raise _row_error(path, line_number, "word contains a control character")
                try:
                    frequency = int(fields[-1], 10)
                except ValueError as error:
                    raise _row_error(path, line_number, "frequency must be an integer") from error
                if frequency <= 0:
                    raise _row_error(path, line_number, "frequency must be positive")

                current = merged.get(word)
                if current is None or frequency > current:
                    merged[word] = frequency

    ordered = sorted(
        merged.items(),
        key=lambda item: (-item[1], item[0].encode("utf-8")),
    )
    return ordered[:maximum]


def _valid_token(token: str) -> bool:
    if not token:
        return False
    if any(unicodedata.category(character).startswith("C") for character in token):
        return False
    return any(
        unicodedata.category(character)[0] in {"L", "M", "N"}
        for character in token
    )


class NianJiebaSegmenter:
    """A private, HMM-disabled Jieba tokenizer with optional Nian dictionaries."""

    def __init__(self, config: SegmenterConfig) -> None:
        self._tokenizer = jieba.Tokenizer()
        self._tokenizer.initialize()
        for word, frequency in load_nian_words(
            config.dictionary_paths,
            config.maximum_user_words,
        ):
            self._tokenizer.add_word(word, freq=frequency)

    def tokenize(self, text: str) -> list[str]:
        tokens: list[str] = []
        for raw_token in self._tokenizer.cut(text, HMM=False):
            token = raw_token.strip()
            if _valid_token(token):
                tokens.append(token)
        return tokens

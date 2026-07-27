"""Vocabulary selection and sparse maximum-likelihood probabilities."""

from dataclasses import dataclass
import math
import struct
from typing import Iterable, Mapping

from .counter import CountSet


def utf8_key(word: str) -> bytes:
    return word.encode("utf-8")


def select_vocabulary(
    counts: Mapping[str, int],
    min_count: int = 1,
    max_vocabulary: int = 0,
) -> tuple[str, ...]:
    if min_count < 1:
        raise ValueError("min_count must be positive")
    if max_vocabulary < 0:
        raise ValueError("max_vocabulary cannot be negative")
    eligible = [(word, count) for word, count in counts.items() if count >= min_count]
    eligible.sort(key=lambda item: (-item[1], utf8_key(item[0])))
    selected = eligible if max_vocabulary == 0 else eligible[:max_vocabulary]
    return tuple(sorted((word for word, _ in selected), key=utf8_key))


def _float32_log(numerator: int, denominator: int) -> float:
    if numerator <= 0 or denominator <= 0:
        raise ValueError("probability counts must be positive")
    probability = numerator / denominator
    if probability > 1.0:
        raise ValueError("conditional probability exceeds one")
    value = math.log(probability)
    value = struct.unpack("<f", struct.pack("<f", value))[0]
    if not math.isfinite(value) or value > 0.0:
        raise ValueError("probability must be finite and non-positive")
    return value


@dataclass(frozen=True)
class ProbabilityTables:
    unigram: Mapping[str, float]
    bigram: Mapping[tuple[str, str], float]
    trigram: Mapping[tuple[str, str, str], float]

    def all_values(self) -> Iterable[float]:
        yield from self.unigram.values()
        yield from self.bigram.values()
        yield from self.trigram.values()


def calculate_probabilities(
    counts: CountSet,
    *,
    order: int = 3,
    min_unigram_count: int = 1,
    min_bigram_count: int = 1,
    min_trigram_count: int = 1,
) -> ProbabilityTables:
    if order not in (1, 2, 3):
        raise ValueError("order must be 1, 2, or 3")
    if min(min_unigram_count, min_bigram_count, min_trigram_count) < 1:
        raise ValueError("minimum counts must be positive")

    vocabulary = {
        word for word, count in counts.unigram.items() if count >= min_unigram_count
    }
    total_tokens = sum(counts.unigram[word] for word in vocabulary)
    if total_tokens <= 0:
        raise ValueError("no retained tokens")

    unigram: dict[str, float] = {}
    for word in sorted(vocabulary, key=utf8_key):
        unigram[word] = _float32_log(counts.unigram[word], total_tokens)

    bigram: dict[tuple[str, str], float] = {}
    if order >= 2:
        for key, count in sorted(
            counts.bigram.items(),
            key=lambda item: tuple(utf8_key(word) for word in item[0]),
        ):
            previous, word = key
            if (
                count >= min_bigram_count
                and previous in vocabulary
                and word in vocabulary
            ):
                bigram[key] = _float32_log(count, counts.unigram[previous])

    trigram: dict[tuple[str, str, str], float] = {}
    if order >= 3:
        for key, count in sorted(
            counts.trigram.items(),
            key=lambda item: tuple(utf8_key(word) for word in item[0]),
        ):
            first, second, word = key
            if count < min_trigram_count or any(part not in vocabulary for part in key):
                continue
            context = (first, second)
            denominator = counts.bigram.get(context, 0)
            trigram[key] = _float32_log(count, denominator)

    return ProbabilityTables(unigram, bigram, trigram)

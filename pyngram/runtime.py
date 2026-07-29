"""Runtime .ngram model with query API matching C++ backoff."""
from __future__ import annotations
import math
from dataclasses import dataclass
from pathlib import Path
from typing import Sequence
from pyngram.format import (UNIGRAM_STRUCT, BIGRAM_STRUCT, TRIGRAM_STRUCT, validate_ngram, NgramMetadata)
FLOOR = -20.0
@dataclass(frozen=True)
class SentenceScore:
    tokens: int
    oov_tokens: int
    log_probability: float
    perplexity: float
class NgramModel:
    """Matching C++ NgramModel::score: trigram->bigram->unigram->floor."""
    def __init__(self, data: bytes) -> None:
        self._meta = validate_ngram(data)
        self._words = self._meta.words
        self._wpos = {w: i for i, w in enumerate(self._words)}
        self._uni, self._bi, self._tri = {}, {}, {}
        m = self._meta
        for i in range(m.unigram_count):
            wid, prob = UNIGRAM_STRUCT.unpack_from(data, m.unigram_offset + i * UNIGRAM_STRUCT.size)
            self._uni[wid] = prob
        for i in range(m.bigram_count):
            pw, w, prob = BIGRAM_STRUCT.unpack_from(data, m.bigram_offset + i * BIGRAM_STRUCT.size)
            self._bi[(pw, w)] = prob
        for i in range(m.trigram_count):
            fw, sw, tw, prob = TRIGRAM_STRUCT.unpack_from(data, m.trigram_offset + i * TRIGRAM_STRUCT.size)
            self._tri[(fw, sw, tw)] = prob
    @classmethod
    def from_path(cls, path: Path) -> NgramModel:
        if isinstance(path, str):
            path = Path(path)
        return cls(path.read_bytes())
    @classmethod
    def from_bytes(cls, data: bytes) -> NgramModel:
        return cls(data)
    @property
    def metadata(self) -> NgramMetadata:
        return self._meta
    @property
    def vocabulary(self) -> tuple[str, ...]:
        return self._words
    @property
    def vocabulary_count(self) -> int:
        return self._meta.vocabulary_count
    def word_id(self, word: str) -> int | None:
        return self._wpos.get(word)
    def lookup_unigram(self, word_id: int) -> float:
        return self._uni.get(word_id, FLOOR)
    def lookup_bigram(self, prev_id: int, word_id: int) -> float | None:
        return self._bi.get((prev_id, word_id))
    def lookup_trigram(self, first_id: int, second_id: int, word_id: int) -> float | None:
        return self._tri.get((first_id, second_id, word_id))
    def prob_unigram(self, word: str) -> float:
        wid = self._wpos.get(word)
        return self._uni.get(wid, FLOOR) if wid is not None else FLOOR
    def prob_bigram(self, prev_word: str, word: str) -> float | None:
        p = self._wpos.get(prev_word)
        w = self._wpos.get(word)
        return self._bi.get((p, w)) if p is not None and w is not None else None
    def prob_trigram(self, first: str, second: str, word: str) -> float | None:
        f = self._wpos.get(first)
        s = self._wpos.get(second)
        w = self._wpos.get(word)
        return self._tri.get((f, s, w)) if f is not None and s is not None and w is not None else None
    def score(self, tokens: Sequence[str]) -> SentenceScore:
        ids = [self._wpos.get(t) for t in tokens]
        total, oov = 0.0, 0
        for i, wid in enumerate(ids):
            prob = FLOOR
            if wid is not None:
                found = False
                if i >= 2 and ids[i-2] is not None and ids[i-1] is not None:
                    v = self._tri.get((ids[i-2], ids[i-1], wid))
                    if v is not None:
                        prob, found = v, True
                if not found and i >= 1 and ids[i-1] is not None:
                    v = self._bi.get((ids[i-1], wid))
                    if v is not None:
                        prob, found = v, True
                if not found:
                    prob = self._uni.get(wid, FLOOR)
            else:
                oov += 1
            total += prob
        n = len(ids)
        avg = total / n if n else 0.0
        ppl = math.exp(-avg) if avg != 0.0 else float("inf")
        return SentenceScore(n, oov, total, ppl)

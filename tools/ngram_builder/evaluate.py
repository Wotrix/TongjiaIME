#!/usr/bin/env python3
"""Python holdout evaluator matching the C++ Runtime NgramModel backoff."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import struct
import sys
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Sequence

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ngram_builder.ngram_format import (
    MAGIC, VERSION, HEADER_STRUCT, VOCABULARY_STRUCT,
    UNIGRAM_STRUCT, BIGRAM_STRUCT, TRIGRAM_STRUCT,
    NgramMetadata, validate_ngram,
)

_FLOOR = -20.0


@dataclass(frozen=True)
class SentenceScore:
    tokens: int
    oov_tokens: int
    log_probability: float
    perplexity: float


@dataclass(frozen=True)
class EvalResults:
    sentences: int
    tokens: int
    oov_tokens: int
    oov_rate: float
    total_log_probability: float
    average_log_probability: float
    perplexity: float
    p50_perplexity: float
    p90_perplexity: float
    p99_perplexity: float
    max_perplexity: float


class _NgramModel:
    def __init__(self, data: bytes) -> None:
        self._meta = validate_ngram(data)
        self._words = self._meta.words
        self._wpos = {w: i for i, w in enumerate(self._words)}
        self._data = data
        self._uni: dict[int, float] = {}
        self._bi: dict[tuple[int, int], float] = {}
        self._tri: dict[tuple[int, int, int], float] = {}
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

    def score(self, tokens: list[str]) -> SentenceScore:
        ids: list[int | None] = [self._wpos.get(t) for t in tokens]
        total, oov = 0.0, 0
        for i, wid in enumerate(ids):
            prob = _FLOOR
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
                    prob = self._uni.get(wid, _FLOOR)
            else:
                oov += 1
            total += prob
        n = len(ids)
        avg = total / n if n else 0.0
        ppl = math.exp(-avg) if avg != 0.0 else float('inf')
        return SentenceScore(n, oov, total, ppl)


def evaluate(model_path: Path, holdout_path: Path, max_sent: int = 0) -> EvalResults:
    model = _NgramModel(model_path.read_bytes())
    tok, oovs, logp = 0, 0, 0.0
    ppls: list[float] = []
    with holdout_path.open('r', encoding='utf-8') as f:
        for n, line in enumerate(f):
            if max_sent and n >= max_sent:
                break
            line = line.strip()
            if not line:
                continue
            ss = model.score(line.split())
            tok += ss.tokens
            oovs += ss.oov_tokens
            logp += ss.log_probability
            ppls.append(ss.perplexity)
    if not ppls:
        return EvalResults(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
    avg = logp / tok
    ppl_sorted = sorted(ppls)
    def ptile(data, p):
        if not data:
            return 0.0
        k = (p / 100.0) * (len(data) - 1)
        f, c = math.floor(k), math.ceil(k)
        return data[int(k)] if f == c else data[f] * (c - k) + data[c] * (k - f)
    return EvalResults(len(ppls), tok, oovs, round(oovs / tok, 6),
        round(logp, 6), round(avg, 6), round(math.exp(-avg), 6),
        round(ptile(ppl_sorted, 50), 6),
        round(ptile(ppl_sorted, 90), 6),
        round(ptile(ppl_sorted, 99), 6),
        round(ppl_sorted[-1], 6))


def _report(model_path, holdout_path, results, elapsed):
    md, hd = model_path.read_bytes(), holdout_path.read_bytes()
    return {
        'report_version': 1, 'task': 'holdout_evaluation',
        'model': {'path': str(model_path), 'sha256': hashlib.sha256(md).hexdigest(), 'size_bytes': len(md)},
        'holdout': {'path': str(holdout_path), 'sha256': hashlib.sha256(hd).hexdigest(), 'size_bytes': len(hd)},
        'results': {
            'sentences': results.sentences, 'tokens': results.tokens,
            'oov_tokens': results.oov_tokens, 'oov_rate': results.oov_rate,
            'total_log_probability': results.total_log_probability,
            'average_log_probability': results.average_log_probability,
            'perplexity': results.perplexity,
            'perplexity_percentiles': {
                'p50': results.p50_perplexity, 'p90': results.p90_perplexity, 'p99': results.p99_perplexity
            },
            'max_perplexity': results.max_perplexity,
        },
        'dependencies': {'python': platform.python_version()},
        'elapsed_seconds': round(elapsed, 6),
    }


def _parse(argv=None):
    p = argparse.ArgumentParser(description='Evaluate ngram model against holdout corpus.')
    p.add_argument('--model', required=True, type=Path)
    p.add_argument('--holdout', required=True, type=Path)
    p.add_argument('--output', required=True, type=Path)
    p.add_argument('--max-sentences', type=int, default=0)
    return p.parse_args(argv)


def main(argv=None):
    args = _parse(argv)
    started = time.perf_counter()
    results = evaluate(args.model, args.holdout, args.max_sentences)
    report = _report(args.model, args.holdout, results, time.perf_counter() - started)
    os.makedirs(args.output.parent, exist_ok=True)
    data = (json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + '\n').encode('utf-8')
    args.output.write_bytes(data)
    print(f'Perplexity: {results.perplexity}  Sentences: {results.sentences}  Tokens: {results.tokens}')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

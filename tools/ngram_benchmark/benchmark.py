#!/usr/bin/env python3
"""NianIME N-gram Language Model Benchmark.

Compares corpus perplexity with and without the loaded .ngram model.
"""
from __future__ import annotations
import argparse, hashlib, json, math, os, platform, sys, time
from dataclasses import dataclass, asdict
from pathlib import Path
from typing import Any, Sequence
sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from pyngram.runtime import NgramModel, SentenceScore
_FLOOR = -20.0
@dataclass(frozen=True)
class BenchmarkResults:
    model_path: str; model_sha256: str; model_size_bytes: int
    vocabulary_count: int; unigram_count: int; bigram_count: int; trigram_count: int
    sentences: int; tokens: int; oov_tokens: int; oov_rate: float
    perplexity: float; average_log_probability: float
    elapsed_seconds: float
def run_benchmark(model_path: Path, holdout_path: Path, max_sentences: int = 0) -> BenchmarkResults:
    model_data = model_path.read_bytes()
    model = NgramModel(model_data)
    total_tokens, total_oov, total_logp, sent_count = 0, 0, 0.0, 0
    with holdout_path.open("r", encoding="utf-8") as f:
        for n, line in enumerate(f):
            if max_sentences and n >= max_sentences: break
            line = line.strip()
            if not line: continue
            ss = model.score(line.split())
            total_tokens += ss.tokens; total_oov += ss.oov_tokens
            total_logp += ss.log_probability; sent_count += 1
    avg = total_logp / total_tokens if total_tokens else 0.0
    return BenchmarkResults(
        model_path=str(model_path),
        model_sha256=hashlib.sha256(model_data).hexdigest(),
        model_size_bytes=len(model_data),
        vocabulary_count=model.vocabulary_count,
        unigram_count=model.metadata.unigram_count,
        bigram_count=model.metadata.bigram_count,
        trigram_count=model.metadata.trigram_count,
        sentences=sent_count, tokens=total_tokens,
        oov_tokens=total_oov, oov_rate=round(total_oov/total_tokens, 6) if total_tokens else 0,
        perplexity=round(math.exp(-avg), 6),
        average_log_probability=round(avg, 6),
        elapsed_seconds=0.0,
    )
def main(argv: Sequence[str] | None = None) -> int:
    p = argparse.ArgumentParser(description="NianIME ngram benchmark")
    p.add_argument("--model", required=True, type=Path)
    p.add_argument("--holdout", required=True, type=Path)
    p.add_argument("--output", required=True, type=Path)
    p.add_argument("--max-sentences", type=int, default=0)
    args = p.parse_args(argv)
    started = time.perf_counter()
    results = run_benchmark(args.model, args.holdout, args.max_sentences)
    elapsed = time.perf_counter() - started
    report = asdict(results)
    report["elapsed_seconds"] = round(elapsed, 6)
    report["benchmark_version"] = 1
    report["tool"] = "pyngram benchmark"
    report["python"] = platform.python_version()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    data = (json.dumps(report, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
    args.output.write_bytes(data)
    print(f"Perplexity: {results.perplexity} | Sentences: {results.sentences} | Tokens: {results.tokens} | OOV: {results.oov_rate*100:.2f}%")
    return 0
if __name__ == "__main__":
    raise SystemExit(main())

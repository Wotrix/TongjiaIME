"""Tests for Python holdout evaluator."""
import json
import math
import subprocess
import sys
from pathlib import Path
import pytest
from tools.ngram_builder.counter import CountSet
from tools.ngram_builder.ngram_format import compile_ngram
from tools.ngram_builder.probability import calculate_probabilities
from tools.ngram_builder.evaluate import evaluate, _NgramModel, _FLOOR
def _build_tiny_ngram(order=3):
    raw = CountSet(
        unigram={"a": 1, "b": 2, "c": 2},
        bigram={("a","b"): 1, ("b","c"): 1},
        trigram={("a","b","c"): 1, ("b","c","d"): 1},
        sentence_count=2, token_count=6,
        changed_line_count=0, discarded_token_count=0, empty_line_count=0, spill_run_count=0,
    )
    tables = calculate_probabilities(raw, min_unigram_count=1, min_bigram_count=1, min_trigram_count=1)
    vocab = tuple(raw.unigram.keys())
    return compile_ngram(vocab, tables, order=order)
def test_oov_gets_floor():
    data = _build_tiny_ngram()
    model = _NgramModel(data)
    ss = model.score(["__OOV__"])
    assert ss.tokens == 1
    assert ss.oov_tokens == 1
    assert ss.log_probability == _FLOOR
def test_known_word_non_positive():
    data = _build_tiny_ngram()
    model = _NgramModel(data)
    ss = model.score(["a"])
    assert ss.tokens == 1
    assert ss.oov_tokens == 0
    assert ss.log_probability <= 0.0
    assert math.isfinite(ss.perplexity)
def test_trigram_backoff():
    data = _build_tiny_ngram(order=3)
    model = _NgramModel(data)
    ss = model.score(["a", "b", "c"])
    assert ss.tokens == 3
    assert ss.oov_tokens == 0
    assert ss.log_probability > _FLOOR
    assert ss.log_probability < 0.0
def test_empty_sentence():
    data = _build_tiny_ngram()
    model = _NgramModel(data)
    ss = model.score([])
    assert ss.tokens == 0
    assert ss.perplexity == float('inf')
def test_evaluate_empty_holdout(tmp_path):
    mp = tmp_path / "m.ngram"
    mp.write_bytes(_build_tiny_ngram())
    hp = tmp_path / "h.txt"
    hp.write_text("", encoding="utf-8")
    r = evaluate(mp, hp)
    assert r.sentences == 0
def test_evaluate_known(tmp_path):
    mp = tmp_path / "m.ngram"
    mp.write_bytes(_build_tiny_ngram())
    hp = tmp_path / "h.txt"
    hp.write_text("a b c\n", encoding="utf-8")
    r = evaluate(mp, hp)
    assert r.sentences == 1
    assert r.tokens == 3
    assert r.perplexity > 0
def test_evaluate_report(tmp_path):
    mp = tmp_path / "m.ngram"
    mp.write_bytes(_build_tiny_ngram())
    hp = tmp_path / "h.txt"
    hp.write_text("a b c\n", encoding="utf-8")
    op = tmp_path / "r.json"
    from tools.ngram_builder.evaluate import main
    main(["--model", str(mp), "--holdout", str(hp), "--output", str(op)])
    report = json.loads(op.read_text(encoding="utf-8"))
    assert report["report_version"] == 1
    assert report["results"]["perplexity"] > 0
def test_evaluate_cli(tmp_path):
    mp = tmp_path / "m.ngram"
    mp.write_bytes(_build_tiny_ngram())
    hp = tmp_path / "h.txt"
    hp.write_text("a b c\n", encoding="utf-8")
    op = tmp_path / "r.json"
    script = Path(__file__).resolve().parents[3] / "tools/ngram_builder/evaluate.py"
    cp = subprocess.run([sys.executable, str(script), "--model", str(mp), "--holdout", str(hp), "--output", str(op)], capture_output=True, text=True)
    assert cp.returncode == 0
    assert op.exists()
def test_oov_rate(tmp_path):
    mp = tmp_path / "m.ngram"
    mp.write_bytes(_build_tiny_ngram())
    hp = tmp_path / "h.txt"
    hp.write_text("__X__ a __Y__", encoding="utf-8")
    r = evaluate(mp, hp)
    assert r.oov_tokens == 2
    assert r.oov_rate > 0

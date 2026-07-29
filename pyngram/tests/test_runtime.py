"""Tests for pyngram.runtime NgramModel."""
from pathlib import Path
import pytest
from pyngram.runtime import NgramModel, SentenceScore
_MODEL = Path("data/language/core50k.ngram")
_DATA = _MODEL.read_bytes() if _MODEL.exists() else None
def _model():
    if _DATA is None:
        pytest.skip("core50k.ngram not available (run training first)")
    return NgramModel(_DATA)
def test_load_vocabulary():
    m = _model()
    assert m.vocabulary_count == m.metadata.vocabulary_count
    assert m.vocabulary_count > 0
    assert len(m.vocabulary) == m.vocabulary_count
def test_word_id_known():
    m = _model()
    wids = [m.word_id(w) for w in ["人工智能", "是", "计算机", "科学"]]
    assert all(w is not None for w in wids), "expected words not in vocabulary"
def test_word_id_oov():
    m = _model()
    assert m.word_id("__NON_EXISTENT_WORD__") is None
def test_lookup_unigram():
    m = _model()
    wid = m.word_id("人工智能")
    assert wid is not None
    prob = m.lookup_unigram(wid)
    assert prob <= 0.0
def test_lookup_bigram():
    m = _model()
    w1, w2 = m.word_id("计算机"), m.word_id("科学")
    if w1 is not None and w2 is not None:
        prob = m.lookup_bigram(w1, w2)
        assert prob is None or prob <= 0.0
def test_lookup_trigram():
    m = _model()
    f = m.word_id("自然")
    s = m.word_id("语言")
    t = m.word_id("处理")
    if f is not None and s is not None and t is not None:
        prob = m.lookup_trigram(f, s, t)
        assert prob is None or prob <= 0.0
def test_score_known_sentence():
    m = _model()
    ss = m.score(["人工智能", "是", "计算机", "科学"])
    assert ss.tokens == 4
    assert ss.oov_tokens == 0
    assert ss.log_probability <= 0.0
    assert ss.perplexity > 0
def test_score_empty():
    m = _model()
    ss = m.score([])
    assert ss.tokens == 0
def test_score_oov():
    m = _model()
    ss = m.score(["__OOV__", "是"])
    assert ss.oov_tokens >= 1
def test_score_consistency_with_evaluate():
    if _DATA is None:
        pytest.skip("core50k.ngram not available")
    from tools.ngram_builder.evaluate import _NgramModel
    pm = NgramModel(_DATA)
    em = _NgramModel(_DATA)
    sentences = [
        ["人工智能", "是", "计算机", "科学"],
        ["今天", "天气", "真", "好"],
        ["我", "爱", "编程"],
        ["自然", "语言", "处理"],
        ["机器", "学习", "是", "人工", "智能", "的", "核心"],
    ]
    for sentence in sentences:
        ps = pm.score(sentence)
        es = em.score(sentence)
        assert abs(ps.log_probability - es.log_probability) < 0.01, (
            f"Mismatch: {ps.log_probability} vs {es.log_probability}"
        )

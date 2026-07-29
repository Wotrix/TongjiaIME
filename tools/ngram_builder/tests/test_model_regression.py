import pytest
from pathlib import Path

_MODEL_PATH = Path("data/language/core50k.ngram")
_HAS_MODEL = _MODEL_PATH.exists()

pytestmark = pytest.mark.skipif(not _HAS_MODEL, reason="core50k.ngram not available")

@pytest.fixture(scope="module")
def model():
    import sys; sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
    from pyngram.runtime import NgramModel as M
    return M(_MODEL_PATH.read_bytes())

class TestModelRegression:

    def test_load(self, model):
        assert model.vocabulary_count == 194152

    def test_vocabulary_size(self, model):
        assert len(model.vocabulary) == 194152

    def test_known_word_人工智能(self, model):
        assert model.word_id("人工智能") is not None

    def test_known_word_中国(self, model):
        assert model.word_id("中国") is not None

    def test_known_word_北京(self, model):
        assert model.word_id("北京") is not None

    def test_known_word_学习(self, model):
        assert model.word_id("学习") is not None

    def test_known_word_数据(self, model):
        assert model.word_id("数据") is not None

    def test_oov_word_none(self, model):
        assert model.word_id("__OOV_TEST_WORD__") is None

    def test_unigram_finite(self, model):
        wid = model.word_id("中国")
        assert wid is not None
        prob = model.lookup_unigram(wid)
        assert prob <= 0.0

    def test_bigram_common(self, model):
        w1, w2 = model.word_id("人工"), model.word_id("智能")
        if w1 is not None and w2 is not None:
            prob = model.lookup_bigram(w1, w2)
            assert prob is None or prob <= 0.0

    def test_trigram_common(self, model):
        f = model.word_id("人工")
        s = model.word_id("智能")
        t = model.word_id("是")
        if f is not None and s is not None and t is not None:
            prob = model.lookup_trigram(f, s, t)
            assert prob is None or prob <= 0.0

    def test_score_known_sentence(self, model):
        ss = model.score(["北京", "是", "中国", "首都"])
        assert ss.tokens == 4
        assert ss.oov_tokens == 0
        assert ss.log_probability <= 0.0
        assert ss.perplexity > 0

    def test_score_tech_sentence(self, model):
        ss = model.score(["机器", "学习", "是", "重要", "方向"])
        assert ss.tokens == 5
        assert ss.oov_tokens == 0
        assert ss.log_probability <= 0.0

    def test_oov_fallback(self, model):
        ss = model.score(["__OOV__", "测试"])
        assert ss.oov_tokens >= 1

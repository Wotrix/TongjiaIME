from __future__ import annotations

import pytest

from pinyin_converter import to_pinyin_syllables


def test_converts_chinese_to_lowercase_syllables() -> None:
    assert to_pinyin_syllables("中国") == ("zhong", "guo")


def test_normalizes_u_umlaut_to_v() -> None:
    assert to_pinyin_syllables("女") == ("nv",)


def test_rejects_non_chinese_input() -> None:
    with pytest.raises(ValueError, match="Chinese"):
        to_pinyin_syllables("AI")


from pathlib import Path

import jieba
import pytest

from tools.ngram_builder.segmenter import (
    NianJiebaSegmenter,
    SegmenterConfig,
    load_nian_words,
)


def _write_dictionary(path: Path, lines: list[str]) -> None:
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def test_load_nian_words_merges_duplicates_and_applies_stable_cap(tmp_path: Path):
    core = tmp_path / "core.dict"
    tech = tmp_path / "tech.dict"
    _write_dictionary(core, ["中国 zhong guo 100", "人工 ren gong 200", "并列 bing lie 150"])
    _write_dictionary(tech, ["中国 zhong guo 300", "阿词 a ci 150"])

    assert load_nian_words((core, tech), maximum=3) == [
        ("中国", 300),
        ("人工", 200),
        ("并列", 150),
    ]
    assert NianJiebaSegmenter
    assert SegmenterConfig


@pytest.mark.parametrize(
    "line",
    [
        "缺少频率 que shao",
        "非整数 fei zheng shu many",
        "无拼音 10",
        "零频率 ling pin lv 0",
        "超" * 129 + " chang 1",
    ],
)
def test_load_nian_words_rejects_malformed_rows(tmp_path: Path, line: str):
    dictionary = tmp_path / "bad.dict"
    _write_dictionary(dictionary, [line])

    with pytest.raises(ValueError, match=r"bad\.dict:1"):
        load_nian_words((dictionary,), maximum=10)


def test_segmenter_is_repeatable_preserves_technical_tokens_and_is_private(tmp_path: Path):
    dictionary = tmp_path / "custom.dict"
    private_word = "念输入法测试专词"
    _write_dictionary(dictionary, [f"{private_word} nian shu ru fa 999999"])
    config = SegmenterConfig(dictionary_paths=(dictionary,))

    first_segmenter = NianJiebaSegmenter(config)
    second_segmenter = NianJiebaSegmenter(config)
    text = f"NianIME 使用 C++ 于 2026 年 {private_word}；\x00 !!!"
    first = first_segmenter.tokenize(text)

    assert first == first_segmenter.tokenize(text)
    assert first == second_segmenter.tokenize(text)
    assert {"NianIME", "C++", "2026", private_word} <= set(first)
    assert private_word not in jieba.dt.FREQ
    assert all(token.strip() and token not in {"；", "\x00", "!", "!!!"} for token in first)

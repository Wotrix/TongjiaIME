from __future__ import annotations

from pathlib import Path

import pytest

from exporter import export_runtime, is_runtime_line_compatible, parse_nlf_line


def test_parse_nlf_line_accepts_exact_v1_shape() -> None:
    entry = parse_nlf_line("人工智能\tren gong zhi neng\t90000\ttech", 1)
    assert entry.word == "人工智能"
    assert entry.pinyin == ("ren", "gong", "zhi", "neng")
    assert entry.frequency == 90000
    assert entry.tag == "tech"


@pytest.mark.parametrize(
    "line",
    [
        "中国\tzhong guo\t1",
        "中国\tzhong guo\t0\tcommon",
        "中国\tZhong guo\t1\tcommon",
        "中国\tzhong guo\t1\tunknown",
        "AI\tai\t1\ttech",
    ],
)
def test_parse_nlf_line_rejects_malformed_entries(line: str) -> None:
    with pytest.raises(ValueError):
        parse_nlf_line(line, 3)


def test_export_runtime_removes_only_tag(tmp_path: Path) -> None:
    source = tmp_path / "input.nlf"
    output = tmp_path / "output.dict"
    source.write_text(
        "中国\tzhong guo\t100\tcommon\n人工智能\tren gong zhi neng\t90\ttech\n",
        encoding="utf-8",
    )

    count = export_runtime(source, output)

    assert count == 2
    assert output.read_bytes() == (
        "中国 zhong guo 100\n人工智能 ren gong zhi neng 90\n"
    ).encode("utf-8")


def test_runtime_contract_requires_word_pinyin_and_numeric_last_token() -> None:
    assert is_runtime_line_compatible("中国 zhong guo 100")
    assert not is_runtime_line_compatible("中国 100")
    assert not is_runtime_line_compatible("中国 zhong guo common")
    assert not is_runtime_line_compatible("中国 Zhong guo 100")


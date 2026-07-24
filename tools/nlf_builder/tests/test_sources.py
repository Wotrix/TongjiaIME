from __future__ import annotations

from pathlib import Path

from sources import SourceEntry, read_jieba, read_rime, read_thuocl_source


def test_rime_reader_skips_yaml_header_and_parses_frequency(tmp_path: Path) -> None:
    source = tmp_path / "luna_pinyin.dict.yaml"
    source.write_text(
        "---\n"
        "name: luna_pinyin\n"
        'version: "1"\n'
        "...\n"
        "# comment\n"
        "你好\tni hao\t20\tunsupported metadata\n"
        "中文\tzhong wen\n"
        "单列\n",
        encoding="utf-8",
    )

    assert read_rime(source, []) == [
        SourceEntry("你好", 20, "rime"),
        SourceEntry("中文", 1, "rime"),
        SourceEntry("单列", 1, "rime"),
    ]


def test_rime_reader_preserves_two_column_numeric_frequency(tmp_path: Path) -> None:
    source = tmp_path / "luna_pinyin.basis.dict.yaml"
    source.write_text("---\nname: basis\n...\n次元\t42\n", encoding="utf-8")
    skipped = []

    entries = read_rime(source, skipped)

    assert entries == [SourceEntry("次元", 42, "rime")]
    assert skipped == []


def test_rime_reader_reports_invalid_frequency_without_crashing(tmp_path: Path) -> None:
    source = tmp_path / "bad.dict.yaml"
    source.write_text("坏数据\thuai shu ju\tnot-a-number\n", encoding="utf-8")
    skipped = []

    assert read_rime(source, skipped) == []
    assert len(skipped) == 1
    assert skipped[0].dataset == "core"
    assert skipped[0].source == source.name
    assert skipped[0].reason == "frequency must be a positive integer"


def test_jieba_reader_extracts_optional_tag(tmp_path: Path) -> None:
    source = tmp_path / "jieba.dict.txt"
    source.write_text(
        "人工智能 10000 n\n"
        "自然语言 9000\n"
        "# comment\n",
        encoding="utf-8",
    )

    assert read_jieba(source, []) == [
        SourceEntry("人工智能", 10000, "jieba", "n"),
        SourceEntry("自然语言", 9000, "jieba"),
    ]


def test_jieba_reader_reports_malformed_rows(tmp_path: Path) -> None:
    source = tmp_path / "jieba.dict.txt"
    source.write_text("缺频率\n坏数据 x v\n", encoding="utf-8")
    skipped = []

    assert read_jieba(source, skipped) == []
    assert [record.reason for record in skipped] == [
        "expected Jieba word frequency [tag]",
        "frequency must be a positive integer",
    ]


def test_thuocl_adapter_returns_source_entries_without_generating_pinyin(
    tmp_path: Path,
) -> None:
    source = tmp_path / "THUOCL_IT.txt"
    source.write_text("人工智能\t123456\n坏数据\tabc\n", encoding="utf-8")
    skipped = []

    assert read_thuocl_source(source, "tech", skipped) == [
        SourceEntry("人工智能", 123456, "thuocl", "tech")
    ]
    assert len(skipped) == 1
    assert skipped[0].reason == "frequency must be a positive integer"

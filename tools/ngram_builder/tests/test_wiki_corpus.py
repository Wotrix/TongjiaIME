import bz2
from pathlib import Path

from tools.ngram_builder.wiki_corpus import (
    WikiPage,
    holdout_partition,
    iter_main_pages,
    plain_prose,
    split_sentences,
)


def test_plain_prose_removes_markup_references_and_urls():
    source = (
        "'''人工智能'''是[[计算机科学|计算机科学]]的一部分"
        "<ref>不应保留的引用 https://ref.example</ref>。"
        "访问https://example.com/path?q=1查看。{{Citation needed}}"
    )
    prose = plain_prose(source)

    assert "人工智能" in prose
    assert "计算机科学" in prose
    assert "不应保留" not in prose
    assert "http" not in prose
    assert "查看" in prose
    assert "Citation needed" not in prose


def test_split_sentences_normalizes_nfkc_lines_and_punctuation():
    assert split_sentences("ＡＩ正在发展。\n中文！？ x。\t第二句!") == [
        "AI正在发展",
        "中文",
        "第二句",
    ]


def test_split_sentences_rejects_controls_and_short_fragments():
    assert split_sentences("好。人工\x00智能。OK。") == ["OK"]


def test_holdout_partition_is_deterministic_and_approximately_five_percent():
    first = [holdout_partition(str(page_id)) for page_id in range(10_000)]
    second = [holdout_partition(str(page_id)) for page_id in range(10_000)]

    assert first == second
    assert 400 <= sum(first) <= 600


def _write_dump(path: Path) -> None:
    xml = """<?xml version="1.0" encoding="UTF-8"?>
<mediawiki xmlns="http://www.mediawiki.org/xml/export-0.11/">
  <page>
    <title>可见页面</title><ns>0</ns><id>10</id>
    <revision><id>101</id><text xml:space="preserve">第一版</text></revision>
    <revision><id>102</id><text xml:space="preserve">最终正文</text></revision>
  </page>
  <page>
    <title>Talk:讨论页</title><ns>1</ns><id>11</id>
    <revision><id>111</id><text>不应出现</text></revision>
  </page>
  <page>
    <title>重定向页</title><ns>0</ns><id>12</id><redirect title="目标页" />
    <revision><id>121</id><text>#REDIRECT [[目标页]]</text></revision>
  </page>
  <page>
    <title>空正文</title><ns>0</ns><id>13</id>
    <revision><id>131</id><text /></revision>
  </page>
</mediawiki>
"""
    with bz2.open(path, "wt", encoding="utf-8", newline="") as stream:
        stream.write(xml)


def test_iter_main_pages_filters_namespace_redirect_and_empty_text(tmp_path: Path):
    dump = tmp_path / "sample.xml.bz2"
    _write_dump(dump)

    assert list(iter_main_pages(dump)) == [
        WikiPage(page_id="10", title="可见页面", text="最终正文")
    ]

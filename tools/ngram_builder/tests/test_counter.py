from pathlib import Path

import pytest

from tools.ngram_builder.counter import count_corpus, discover_inputs, iter_sentences
from tools.ngram_builder.tokenizer import PretokenizedTokenizer


def test_discover_inputs_is_recursive_filtered_and_deterministic(tmp_path: Path):
    (tmp_path / "z.txt").write_text("后\n", encoding="utf-8")
    nested = tmp_path / "nested"
    nested.mkdir()
    (nested / "a.txt").write_text("前\n", encoding="utf-8")
    (nested / "ignored.md").write_text("忽略\n", encoding="utf-8")

    relative = [path.relative_to(tmp_path).as_posix() for path in discover_inputs(tmp_path)]

    assert relative == ["nested/a.txt", "z.txt"]


def test_iter_sentences_rejects_malformed_utf8_with_path(tmp_path: Path):
    corpus = tmp_path / "bad.txt"
    corpus.write_bytes(b"ok\n\xff")

    with pytest.raises(ValueError, match="bad.txt"):
        list(iter_sentences([corpus], tmp_path, PretokenizedTokenizer()))


def test_discovery_does_not_follow_directory_symlinks(tmp_path: Path):
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "hidden.txt").write_text("不应重复\n", encoding="utf-8")
    root = tmp_path / "root"
    root.mkdir()
    (root / "visible.txt").write_text("可见\n", encoding="utf-8")
    try:
        (root / "linked").symlink_to(outside, target_is_directory=True)
    except OSError:
        pytest.skip("directory symlinks are unavailable")

    assert [path.name for path in discover_inputs(root)] == ["visible.txt"]


def test_count_corpus_preserves_sentence_boundaries():
    fixture = Path(__file__).parent / "fixtures" / "small_corpus.txt"
    paths = discover_inputs(fixture)

    counts = count_corpus(paths, fixture.parent, PretokenizedTokenizer(), order=3)

    assert counts.unigram["人工"] == 2
    assert counts.bigram[("人工", "智能")] == 2
    assert counts.trigram[("人工", "智能", "改变")] == 1
    assert ("结尾", "下一行") not in counts.bigram
    assert counts.sentence_count == 4
    assert counts.token_count == 11


def test_forced_spilling_matches_in_memory_counts(tmp_path: Path):
    fixture = Path(__file__).parent / "fixtures" / "small_corpus.txt"
    paths = discover_inputs(fixture)

    in_memory = count_corpus(paths, fixture.parent, PretokenizedTokenizer(), order=3)
    spilled = count_corpus(
        paths,
        fixture.parent,
        PretokenizedTokenizer(),
        order=3,
        max_count_entries=2,
        work_dir=tmp_path,
    )

    assert spilled == in_memory
    assert list(tmp_path.iterdir()) == []


def test_excluded_tokens_reset_ngram_window(tmp_path: Path):
    corpus = tmp_path / "selected.txt"
    corpus.write_text("保留 丢弃 连接\n", encoding="utf-8")

    counts = count_corpus(
        [corpus],
        tmp_path,
        PretokenizedTokenizer(),
        order=3,
        selected_vocabulary={"保留", "连接"},
    )

    assert counts.unigram == {"保留": 1, "连接": 1}
    assert counts.bigram == {}
    assert counts.trigram == {}


def test_count_corpus_reports_cleaning_statistics(tmp_path: Path):
    corpus = tmp_path / "cleaning.txt"
    corpus.write_text("ＡＩ， ……\n\n", encoding="utf-8")

    counts = count_corpus([corpus], tmp_path, PretokenizedTokenizer(), order=1)

    assert counts.changed_line_count == 1
    assert counts.discarded_token_count == 1
    assert counts.empty_line_count == 1


def test_final_model_limit_fails_and_cleans_spills(tmp_path: Path):
    corpus = tmp_path / "limit.txt"
    corpus.write_text("一 二 三 四\n", encoding="utf-8")
    with pytest.raises(ValueError, match="exceeds max model entries"):
        count_corpus(
            [corpus],
            tmp_path,
            PretokenizedTokenizer(),
            order=3,
            max_count_entries=2,
            max_model_entries=2,
            work_dir=tmp_path,
        )
    assert sorted(path.name for path in tmp_path.iterdir()) == ["limit.txt"]

import hashlib
import json
from pathlib import Path
import subprocess
import sys

import pytest

from tools.ngram_builder.build_ngram import BuildConfig, build_model
from tools.ngram_builder.ngram_format import validate_ngram
from tools.ngram_builder.report import stable_report


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write_corpus(root: Path, creation_order: tuple[str, ...]) -> None:
    root.mkdir()
    rows = {
        "a.txt": "人工 智能 改变 软件\n人工 智能 提升 效率\n",
        "b.txt": "软件 开发 提升 效率\n",
    }
    for name in creation_order:
        (root / name).write_text(rows[name], encoding="utf-8", newline="\n")


def test_build_model_writes_loadable_model_and_report(tmp_path: Path):
    corpus = tmp_path / "corpus"
    write_corpus(corpus, ("b.txt", "a.txt"))
    model = tmp_path / "core.ngram"

    result = build_model(BuildConfig(input_path=corpus, output_path=model, order=3))
    report = json.loads(result.report_path.read_text(encoding="utf-8"))
    metadata = validate_ngram(model.read_bytes())

    assert metadata.order == 3
    assert report["whole_file_sha256"] == sha256(model)
    assert report["content_crc32"] == metadata.content_crc32
    assert [source["path"] for source in report["sources"]] == ["a.txt", "b.txt"]
    assert all(len(source["sha256"]) == 64 for source in report["sources"])
    assert report["counts"]["input_files"] == 2
    assert report["counts"]["vocabulary"] == metadata.vocabulary_count


def test_repeated_builds_are_byte_deterministic(tmp_path: Path):
    first_corpus = tmp_path / "first"
    second_corpus = tmp_path / "second"
    write_corpus(first_corpus, ("a.txt", "b.txt"))
    write_corpus(second_corpus, ("b.txt", "a.txt"))
    first_model = tmp_path / "first.ngram"
    second_model = tmp_path / "second.ngram"

    first = build_model(BuildConfig(first_corpus, first_model, max_count_entries=2))
    second = build_model(BuildConfig(second_corpus, second_model, max_count_entries=2))

    assert first_model.read_bytes() == second_model.read_bytes()
    assert stable_report(first.report) == stable_report(second.report)


def test_pruning_and_order_limits_still_produce_valid_model(tmp_path: Path):
    corpus = tmp_path / "corpus.txt"
    corpus.write_text("常用 词 常用 词\n稀有 项\n", encoding="utf-8")
    model = tmp_path / "pruned.ngram"

    build_model(
        BuildConfig(
            corpus,
            model,
            order=2,
            min_unigram_count=2,
            min_bigram_count=2,
            max_vocabulary=2,
        )
    )
    metadata = validate_ngram(model.read_bytes())

    assert metadata.order == 2
    assert metadata.words == tuple(sorted(("常用", "词"), key=lambda word: word.encode("utf-8")))
    assert metadata.trigram_count == 0


def test_failed_build_does_not_replace_existing_target(tmp_path: Path):
    corpus = tmp_path / "empty.txt"
    corpus.write_text("\n……\n", encoding="utf-8")
    target = tmp_path / "existing.ngram"
    target.write_bytes(b"keep-me")

    with pytest.raises(ValueError, match="no tokens"):
        build_model(BuildConfig(corpus, target))

    assert target.read_bytes() == b"keep-me"
    assert not Path(str(target) + ".report.json").exists()


def test_formal_and_legacy_clis_build_models(tmp_path: Path):
    fixture = Path(__file__).parent / "fixtures" / "small_corpus.txt"
    formal = tmp_path / "formal.ngram"
    legacy = tmp_path / "legacy.ngram"
    project_root = Path(__file__).resolve().parents[3]

    subprocess.run(
        [
            sys.executable,
            str(project_root / "tools/ngram_builder/build_ngram.py"),
            "--input",
            str(fixture),
            "--output",
            str(formal),
            "--order",
            "3",
        ],
        cwd=project_root,
        check=True,
    )
    subprocess.run(
        [
            sys.executable,
            str(project_root / "tools/ngram_builder/ngram_builder.py"),
            str(fixture),
            str(legacy),
            "--order",
            "3",
        ],
        cwd=project_root,
        check=True,
    )

    assert validate_ngram(formal.read_bytes()).order == 3
    assert formal.read_bytes() == legacy.read_bytes()


def test_small_corpus_matches_committed_golden(tmp_path: Path):
    fixtures = Path(__file__).parent / "fixtures"
    corpus = fixtures / "small_corpus.txt"
    golden_model = fixtures / "golden.ngram"
    golden_report = fixtures / "golden.report.json"
    output = tmp_path / "golden.ngram"

    result = build_model(BuildConfig(corpus, output, order=3))
    expected_report = json.loads(golden_report.read_text(encoding="utf-8"))

    assert output.read_bytes() == golden_model.read_bytes()
    assert stable_report(result.report) == expected_report


def test_stable_report_excludes_environment_specific_fields():
    assert stable_report({"python_version": "3.x", "value": 1}) == {"value": 1}

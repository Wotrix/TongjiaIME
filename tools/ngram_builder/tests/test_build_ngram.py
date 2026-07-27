import hashlib
import json
from pathlib import Path
import subprocess
import sys

import pytest

from tools.ngram_builder.build_ngram import BuildConfig, _validate_config, build_model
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


def test_build_aborts_if_corpus_changes_during_counting(tmp_path: Path, monkeypatch):
    import tools.ngram_builder.build_ngram as module

    corpus = tmp_path / "corpus.txt"
    corpus.write_text("人工 智能\n", encoding="utf-8")
    output = tmp_path / "model.ngram"
    real_count_corpus = module.count_corpus
    calls = 0

    def count_then_mutate(*args, **kwargs):
        nonlocal calls
        result = real_count_corpus(*args, **kwargs)
        calls += 1
        if calls == 1:
            corpus.write_text("人工 智能 改变\n", encoding="utf-8")
        return result

    monkeypatch.setattr(module, "count_corpus", count_then_mutate)
    with pytest.raises(ValueError, match="corpus changed during build"):
        module.build_model(module.BuildConfig(corpus, output))

    assert not output.exists()
    assert not Path(str(output) + ".report.json").exists()


def test_build_aborts_if_corpus_file_set_changes_during_counting(
    tmp_path: Path,
    monkeypatch,
):
    import tools.ngram_builder.build_ngram as module

    corpus = tmp_path / "corpus"
    corpus.mkdir()
    (corpus / "a.txt").write_text("人工 智能\n", encoding="utf-8")
    output = tmp_path / "model.ngram"
    real_count_corpus = module.count_corpus
    calls = 0

    def count_then_add_file(*args, **kwargs):
        nonlocal calls
        result = real_count_corpus(*args, **kwargs)
        calls += 1
        if calls == 1:
            (corpus / "b.txt").write_text("语言 模型\n", encoding="utf-8")
        return result

    monkeypatch.setattr(module, "count_corpus", count_then_add_file)
    with pytest.raises(ValueError, match="corpus changed during build"):
        module.build_model(module.BuildConfig(corpus, output))

    assert not output.exists()
    assert not Path(str(output) + ".report.json").exists()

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


def test_output_cannot_overwrite_corpus(tmp_path: Path):
    corpus = tmp_path / "corpus.txt"
    corpus.write_text("人工 智能\n", encoding="utf-8")
    with pytest.raises(ValueError, match="collides"):
        build_model(BuildConfig(corpus, corpus))
    assert corpus.read_text(encoding="utf-8") == "人工 智能\n"


def test_configuration_rejects_non_positive_model_entry_limit(tmp_path: Path):
    with pytest.raises(ValueError, match="max-model-entries"):
        _validate_config(
            BuildConfig(
                tmp_path / "corpus.txt",
                tmp_path / "model.ngram",
                max_model_entries=0,
            )
        )


def test_pair_publication_rolls_back_when_report_replace_fails(tmp_path: Path, monkeypatch):
    import tools.ngram_builder.build_ngram as module
    output = tmp_path / "model.ngram"
    report = tmp_path / "model.ngram.report.json"
    model_temp = tmp_path / "new-model.tmp"
    report_temp = tmp_path / "new-report.tmp"
    output.write_bytes(b"old-model")
    report.write_bytes(b"old-report")
    model_temp.write_bytes(b"new-model")
    report_temp.write_bytes(b"new-report")
    real_replace = module.os.replace
    failed = False

    def failing_replace(source, target):
        nonlocal failed
        if Path(source) == report_temp and not failed:
            failed = True
            raise OSError("injected report publication failure")
        return real_replace(source, target)

    monkeypatch.setattr(module.os, "replace", failing_replace)
    with pytest.raises(OSError, match="injected"):
        module._publish_pair(model_temp, output, report_temp, report)
    assert output.read_bytes() == b"old-model"
    assert report.read_bytes() == b"old-report"


@pytest.mark.parametrize("failed_component", ["model", "report"])
def test_pair_publication_preserves_backup_when_rollback_restore_fails(
    tmp_path: Path,
    monkeypatch,
    failed_component: str,
):
    import tools.ngram_builder.build_ngram as module

    output = tmp_path / "model.ngram"
    report = tmp_path / "model.ngram.report.json"
    model_temp = tmp_path / "new-model.tmp"
    report_temp = tmp_path / "new-report.tmp"
    output.write_bytes(b"old-model")
    report.write_bytes(b"old-report")
    model_temp.write_bytes(b"new-model")
    report_temp.write_bytes(b"new-report")
    failed_target = output if failed_component == "model" else report
    expected_backup = b"old-model" if failed_component == "model" else b"old-report"
    real_replace = module.os.replace

    def failing_replace(source, target):
        source_path = Path(source)
        target_path = Path(target)
        if source_path == report_temp:
            raise OSError("injected report publication failure")
        if source_path.suffix == ".bak" and target_path == failed_target:
            raise OSError(f"injected {failed_component} restore failure")
        return real_replace(source, target)

    monkeypatch.setattr(module.os, "replace", failing_replace)
    with pytest.raises(RuntimeError, match="manual recovery") as error:
        module._publish_pair(model_temp, output, report_temp, report)

    backups = list(tmp_path.glob("*.bak"))
    assert len(backups) == 1
    assert backups[0].read_bytes() == expected_backup
    assert backups[0].name in str(error.value)
    if failed_component == "model":
        assert output.read_bytes() == b"new-model"
        assert report.read_bytes() == b"old-report"
    else:
        assert output.read_bytes() == b"old-model"
        assert not report.exists()

def test_pair_publication_preserves_existing_pair_when_report_backup_fails(
    tmp_path: Path, monkeypatch
):
    import tools.ngram_builder.build_ngram as module

    output = tmp_path / "model.ngram"
    report = tmp_path / "model.ngram.report.json"
    model_temp = tmp_path / "new-model.tmp"
    report_temp = tmp_path / "new-report.tmp"
    output.write_bytes(b"old-model")
    report.write_bytes(b"old-report")
    model_temp.write_bytes(b"new-model")
    report_temp.write_bytes(b"new-report")
    real_replace = module.os.replace

    def failing_replace(source, target):
        if Path(source) == report and Path(target).suffix == ".bak":
            raise OSError("injected report backup failure")
        return real_replace(source, target)

    monkeypatch.setattr(module.os, "replace", failing_replace)
    with pytest.raises(OSError, match="injected"):
        module._publish_pair(model_temp, output, report_temp, report)

    assert output.read_bytes() == b"old-model"
    assert report.read_bytes() == b"old-report"

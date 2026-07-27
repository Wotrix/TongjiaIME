import bz2
import hashlib
import subprocess
import sys
from pathlib import Path

import pytest
import tools.ngram_builder.prepare_wiki_corpus as prepare_module

from tools.ngram_builder.prepare_wiki_corpus import PrepareConfig, prepare
from tools.ngram_builder.wiki_corpus import holdout_partition


def _page(page_id: str, title: str, text: str) -> str:
    return (
        "<page>"
        f"<title>{title}</title><ns>0</ns><id>{page_id}</id>"
        f"<revision><id>9{page_id}</id><text>{text}</text></revision>"
        "</page>"
    )


def _write_dump(path: Path, pages: list[tuple[str, str, str]]) -> str:
    body = "".join(_page(*page) for page in pages)
    xml = (
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>"
        "<mediawiki xmlns=\"http://www.mediawiki.org/xml/export-0.11/\">"
        f"{body}</mediawiki>"
    )
    with bz2.open(path, "wt", encoding="utf-8", newline="") as stream:
        stream.write(xml)
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _partition_id(holdout: bool) -> str:
    for value in range(10_000):
        page_id = str(value)
        if holdout_partition(page_id) is holdout:
            return page_id
    raise AssertionError("partition id not found")


def test_prepare_rejects_source_sha_mismatch_before_creating_output(tmp_path: Path):
    dump = tmp_path / "wiki.xml.bz2"
    _write_dump(dump, [("1", "Page", "NianIME 语料。")])
    output = tmp_path / "prepared"

    with pytest.raises(ValueError, match="source SHA256 mismatch"):
        prepare(PrepareConfig(dump, output, "0" * 64))

    assert not output.exists()


def test_prepare_partitions_deduplicates_and_reports_hashes(tmp_path: Path):
    train_id = _partition_id(False)
    holdout_id = _partition_id(True)
    dump = tmp_path / "wiki.xml.bz2"
    source_sha256 = _write_dump(
        dump,
        [
            (train_id, "Train", "TrainToken 2026。共同 句子。"),
            (holdout_id, "Holdout", "HoldoutToken NianIME。共同 句子。"),
        ],
    )

    result = prepare(
        PrepareConfig(
            input_path=dump,
            output_dir=tmp_path / "prepared",
            source_sha256=source_sha256,
        )
    )

    train_lines = result.train_path.read_text(encoding="utf-8").splitlines()
    holdout_lines = result.holdout_path.read_text(encoding="utf-8").splitlines()
    assert train_lines == ["TrainToken 2026", "共同 句子"]
    assert holdout_lines == ["HoldoutToken NianIME"]
    assert result.report_path.exists()

    report = result.report
    assert report["source"]["sha256"] == source_sha256
    assert report["counts"] == {
        "pages": 2,
        "sentences_seen": 4,
        "sentences_emitted": 3,
        "sentences_rejected": 0,
        "duplicate_sentences": 1,
        "train_sentences": 2,
        "holdout_sentences": 1,
        "tokens": 6,
    }
    assert report["outputs"]["train.txt"]["path"] == "train.txt"
    assert report["outputs"]["holdout.txt"]["path"] == "holdout.txt"
    assert report["outputs"]["train.txt"]["sha256"] == hashlib.sha256(
        result.train_path.read_bytes()
    ).hexdigest()
    assert report["outputs"]["holdout.txt"]["sha256"] == hashlib.sha256(
        result.holdout_path.read_bytes()
    ).hexdigest()
    assert report["dependencies"]["jieba"] == "0.42.1"
    assert report["dependencies"]["mwparserfromhell"] == "0.6.6"


def test_prepare_rejects_invalid_sha_and_invalid_utf8(tmp_path: Path):
    dump = tmp_path / "wiki.xml.bz2"
    source_sha256 = _write_dump(dump, [("1", "Page", "有效 语料。")])

    with pytest.raises(ValueError, match="64 hexadecimal"):
        prepare(PrepareConfig(dump, tmp_path / "invalid-sha", "not-a-sha"))
    assert not (tmp_path / "invalid-sha").exists()

    with bz2.open(dump, "wb") as stream:
        stream.write(
            b'<?xml version="1.0" encoding="UTF-8"?>'
            b'<mediawiki xmlns="http://www.mediawiki.org/xml/export-0.11/">'
            b"\xff</mediawiki>"
        )
    invalid_sha256 = hashlib.sha256(dump.read_bytes()).hexdigest()
    assert invalid_sha256 != source_sha256

    with pytest.raises(ValueError, match="UTF-8"):
        prepare(PrepareConfig(dump, tmp_path / "invalid-utf8", invalid_sha256))
    assert not (tmp_path / "invalid-utf8").exists()


def test_prepare_rolls_back_existing_directory_on_publication_failure(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    dump = tmp_path / "wiki.xml.bz2"
    source_sha256 = _write_dump(dump, [("1", "Page", "NianIME 语料。")])
    output = tmp_path / "prepared"
    output.mkdir()
    marker = output / "marker.txt"
    marker.write_text("old", encoding="utf-8")
    real_replace = prepare_module.os.replace
    failed = False

    def fail_new_directory(source, destination):
        nonlocal failed
        source_path = Path(source)
        destination_path = Path(destination)
        if (
            not failed
            and destination_path == output
            and source_path.name.startswith(".prepared.")
        ):
            failed = True
            raise OSError("simulated publication failure")
        return real_replace(source, destination)

    monkeypatch.setattr(prepare_module.os, "replace", fail_new_directory)

    with pytest.raises(OSError, match="simulated publication failure"):
        prepare(PrepareConfig(dump, output, source_sha256))

    assert marker.read_text(encoding="utf-8") == "old"
    assert sorted(path.name for path in output.iterdir()) == ["marker.txt"]


def test_cli_help_succeeds_with_sys_path_bootstrap(tmp_path: Path):
    """CLI invocation works with sys.path bootstrap."""
    script = Path(__file__).resolve().parents[3] / "tools/ngram_builder/prepare_wiki_corpus.py"
    completed = subprocess.run(
        [sys.executable, str(script), "--help"],
        capture_output=True,
        text=True,
        cwd=str(tmp_path),
    )
    assert completed.returncode == 0
    assert "Prepare deterministic NianIME train and holdout corpora" in completed.stdout
    assert "--source-sha256" in completed.stdout

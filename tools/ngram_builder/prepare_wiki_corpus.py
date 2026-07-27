"""Prepare reproducible train and holdout corpora from a Wikipedia dump."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import sys
import sqlite3
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Sequence
from xml.etree import ElementTree

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import jieba
import mwparserfromhell

from tools.ngram_builder.segmenter import NianJiebaSegmenter, SegmenterConfig
from tools.ngram_builder.wiki_corpus import (
    holdout_partition,
    iter_main_pages,
    plain_prose,
    split_sentences,
)


_SHA256_RE = re.compile(r"[0-9a-fA-F]{64}")


@dataclass(frozen=True)
class PrepareConfig:
    input_path: Path
    output_dir: Path
    source_sha256: str
    dictionary_paths: tuple[Path, ...] = ()
    maximum_user_words: int = 500_000
    maximum_pages: int = 0


@dataclass(frozen=True)
class PrepareResult:
    train_path: Path
    holdout_path: Path
    report_path: Path
    report: dict[str, Any]


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _file_record(path: Path, label: str | None = None) -> dict[str, Any]:
    return {
        "path": label if label is not None else str(path),
        "sha256": _sha256_file(path),
        "size_bytes": path.stat().st_size,
    }


def _validate_config(config: PrepareConfig) -> None:
    if not _SHA256_RE.fullmatch(config.source_sha256):
        raise ValueError("source SHA256 must contain exactly 64 hexadecimal characters")
    if config.maximum_user_words < 0:
        raise ValueError("max-user-words cannot be negative")
    if config.maximum_pages < 0:
        raise ValueError("max-pages cannot be negative")


def _flush_and_sync(stream) -> None:
    stream.flush()
    os.fsync(stream.fileno())


def _remove_sqlite_files(database_path: Path) -> None:
    database_path.unlink(missing_ok=True)
    for suffix in ("-journal", "-wal", "-shm"):
        Path(str(database_path) + suffix).unlink(missing_ok=True)


def _write_report(path: Path, report: dict[str, Any]) -> None:
    data = (
        json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    ).encode("utf-8")
    with path.open("wb") as stream:
        stream.write(data)
        _flush_and_sync(stream)


def _temporary_backup_path(output_dir: Path) -> Path:
    backup = Path(
        tempfile.mkdtemp(
            prefix=f".{output_dir.name}.backup.",
            dir=output_dir.parent,
        )
    )
    backup.rmdir()
    return backup


def _publish_directory(staging_dir: Path, output_dir: Path) -> None:
    backup = _temporary_backup_path(output_dir)
    had_output = output_dir.exists()
    backed_up = False
    published = False
    try:
        if had_output:
            os.replace(output_dir, backup)
            backed_up = True
        os.replace(staging_dir, output_dir)
        published = True
    except Exception:
        if backed_up:
            os.replace(backup, output_dir)
        elif published and output_dir.exists():
            shutil.rmtree(output_dir)
        raise
    finally:
        if backup.exists():
            if backup.is_dir():
                shutil.rmtree(backup)
            else:
                backup.unlink()


def _base_report(
    config: PrepareConfig,
    source_record: dict[str, Any],
    dictionary_records: list[dict[str, Any]],
    counts: dict[str, int],
    train_path: Path,
    holdout_path: Path,
    elapsed_seconds: float,
) -> dict[str, Any]:
    return {
        "report_version": 1,
        "source": source_record,
        "dictionaries": dictionary_records,
        "parameters": {
            "maximum_user_words": config.maximum_user_words,
            "maximum_pages": config.maximum_pages,
            "holdout_modulus": 20,
            "jieba_hmm": False,
        },
        "dependencies": {
            "python": platform.python_version(),
            "jieba": jieba.__version__,
            "mwparserfromhell": mwparserfromhell.__version__,
        },
        "counts": counts,
        "outputs": {
            "train.txt": _file_record(train_path, "train.txt"),
            "holdout.txt": _file_record(holdout_path, "holdout.txt"),
        },
        "elapsed_seconds": round(elapsed_seconds, 6),
    }


def _prepare_staging(
    config: PrepareConfig,
    staging_dir: Path,
    source_record: dict[str, Any],
    dictionary_records: list[dict[str, Any]],
    started: float,
) -> dict[str, Any]:
    train_path = staging_dir / "train.txt"
    holdout_path = staging_dir / "holdout.txt"
    report_path = staging_dir / "prepare.report.json"
    database_path = staging_dir / ".seen.sqlite3"
    counts = {
        "pages": 0,
        "sentences_seen": 0,
        "sentences_emitted": 0,
        "sentences_rejected": 0,
        "duplicate_sentences": 0,
        "train_sentences": 0,
        "holdout_sentences": 0,
        "tokens": 0,
    }
    segmenter = NianJiebaSegmenter(
        SegmenterConfig(
            dictionary_paths=config.dictionary_paths,
            maximum_user_words=config.maximum_user_words,
        )
    )
    connection = sqlite3.connect(database_path)
    try:
        connection.execute("PRAGMA journal_mode=DELETE")
        connection.execute("CREATE TABLE seen(digest BLOB PRIMARY KEY)")
        with (
            train_path.open("w", encoding="utf-8", newline="\n") as train_stream,
            holdout_path.open("w", encoding="utf-8", newline="\n") as holdout_stream,
        ):
            try:
                for page in iter_main_pages(config.input_path):
                    if config.maximum_pages and counts["pages"] >= config.maximum_pages:
                        break
                    counts["pages"] += 1
                    is_holdout = holdout_partition(page.page_id)
                    for sentence in split_sentences(plain_prose(page.text)):
                        counts["sentences_seen"] += 1
                        digest = hashlib.sha256(sentence.encode("utf-8")).digest()
                        cursor = connection.execute(
                            "INSERT OR IGNORE INTO seen(digest) VALUES (?)",
                            (digest,),
                        )
                        if cursor.rowcount == 0:
                            counts["duplicate_sentences"] += 1
                            continue

                        tokens = segmenter.tokenize(sentence)
                        if not tokens:
                            counts["sentences_rejected"] += 1
                            continue
                        line = " ".join(tokens) + "\n"
                        if is_holdout:
                            holdout_stream.write(line)
                            counts["holdout_sentences"] += 1
                        else:
                            train_stream.write(line)
                            counts["train_sentences"] += 1
                        counts["sentences_emitted"] += 1
                        counts["tokens"] += len(tokens)
            except (ElementTree.ParseError, UnicodeError) as error:
                raise ValueError("input is not valid UTF-8 XML") from error
            connection.commit()
            _flush_and_sync(train_stream)
            _flush_and_sync(holdout_stream)
    finally:
        connection.close()
        _remove_sqlite_files(database_path)

    train_path.read_text(encoding="utf-8", errors="strict")
    holdout_path.read_text(encoding="utf-8", errors="strict")
    report = _base_report(
        config,
        source_record,
        dictionary_records,
        counts,
        train_path,
        holdout_path,
        time.perf_counter() - started,
    )
    _write_report(report_path, report)
    report_path.read_text(encoding="utf-8", errors="strict")
    return report


def prepare(config: PrepareConfig) -> PrepareResult:
    """Validate source, prepare both partitions, and publish atomically."""

    started = time.perf_counter()
    _validate_config(config)
    input_path = Path(config.input_path)
    output_dir = Path(config.output_dir)
    actual_source_sha256 = _sha256_file(input_path)
    if actual_source_sha256.lower() != config.source_sha256.lower():
        raise ValueError(
            "source SHA256 mismatch: "
            f"expected {config.source_sha256.lower()}, got {actual_source_sha256}"
        )

    source_record = _file_record(input_path)
    dictionary_records = [_file_record(path) for path in config.dictionary_paths]
    output_dir.parent.mkdir(parents=True, exist_ok=True)
    staging_dir = Path(
        tempfile.mkdtemp(
            prefix=f".{output_dir.name}.",
            suffix=".tmp",
            dir=output_dir.parent,
        )
    )
    try:
        report = _prepare_staging(
            config,
            staging_dir,
            source_record,
            dictionary_records,
            started,
        )
        if _sha256_file(input_path) != actual_source_sha256:
            raise ValueError("source changed during corpus preparation")
        for path, record in zip(config.dictionary_paths, dictionary_records):
            if _sha256_file(path) != record["sha256"]:
                raise ValueError(f"dictionary changed during corpus preparation: {path}")
        _publish_directory(staging_dir, output_dir)
    finally:
        if staging_dir.exists():
            shutil.rmtree(staging_dir)

    return PrepareResult(
        train_path=output_dir / "train.txt",
        holdout_path=output_dir / "holdout.txt",
        report_path=output_dir / "prepare.report.json",
        report=report,
    )


def _parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Prepare deterministic NianIME train and holdout corpora."
    )
    parser.add_argument("--input", required=True, type=Path, dest="input_path")
    parser.add_argument("--output-dir", required=True, type=Path)
    parser.add_argument("--source-sha256", required=True)
    parser.add_argument("--dictionary", action="append", type=Path, default=[])
    parser.add_argument("--max-user-words", type=int, default=500_000)
    parser.add_argument("--max-pages", type=int, default=0)
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = _parse_args(argv)
    result = prepare(
        PrepareConfig(
            input_path=args.input_path,
            output_dir=args.output_dir,
            source_sha256=args.source_sha256,
            dictionary_paths=tuple(args.dictionary),
            maximum_user_words=args.max_user_words,
            maximum_pages=args.max_pages,
        )
    )
    print(result.report_path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

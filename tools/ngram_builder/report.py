"""Deterministic manifest and build-report helpers."""

import hashlib
import json
from pathlib import Path
import platform
from typing import Any, Iterable

from .counter import CountSet
from .ngram_format import NgramMetadata


_VOLATILE_REPORT_FIELDS = frozenset({"elapsed_seconds", "output_path", "python_version"})


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def source_records(paths: Iterable[Path], root: Path) -> list[dict[str, Any]]:
    root = Path(root)
    records: list[dict[str, Any]] = []
    for path in paths:
        path = Path(path)
        try:
            relative = path.relative_to(root).as_posix()
        except ValueError:
            relative = path.name
        data = path.read_bytes()
        records.append(
            {
                "path": relative,
                "sha256": sha256_bytes(data),
                "size_bytes": len(data),
            }
        )
    records.sort(key=lambda record: record["path"].encode("utf-8"))
    return records


def create_report(
    *,
    output_path: Path,
    parameters: dict[str, Any],
    sources: list[dict[str, Any]],
    raw_counts: CountSet,
    retained_counts: CountSet,
    metadata: NgramMetadata,
    model_data: bytes,
    elapsed_seconds: float,
) -> dict[str, Any]:
    return {
        "report_version": 1,
            "normalization_changes": raw_counts.changed_line_count,
            "discarded_tokens": raw_counts.discarded_token_count,
            "empty_lines": raw_counts.empty_line_count,
        "format": "NianIME .ngram v1",
        "output_path": str(output_path),
        "parameters": parameters,
        "sources": sources,
        "counts": {
            "input_files": len(sources),
            "sentences": raw_counts.sentence_count,
            "raw_tokens": raw_counts.token_count,
            "retained_tokens": retained_counts.token_count,
            "raw_vocabulary": len(raw_counts.unigram),
            "vocabulary": metadata.vocabulary_count,
            "unigrams": metadata.unigram_count,
            "bigrams": metadata.bigram_count,
            "trigrams": metadata.trigram_count,
        },
        "content_crc32": metadata.content_crc32,
        "whole_file_sha256": sha256_bytes(model_data),
        "file_size_bytes": len(model_data),
        "python_version": platform.python_version(),
        "elapsed_seconds": round(elapsed_seconds, 6),
    }


def stable_report(report: dict[str, Any]) -> dict[str, Any]:
    """Return the report subset suitable for deterministic regression checks."""

    return {
        key: value
        for key, value in report.items()
        if key not in _VOLATILE_REPORT_FIELDS
    }


def report_bytes(report: dict[str, Any]) -> bytes:
    return (
        json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    ).encode("utf-8")

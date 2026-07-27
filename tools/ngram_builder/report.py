"""Deterministic manifest and build-report helpers."""

import hashlib
import json
from pathlib import Path
import platform
from typing import Any, Iterable

from .counter import CountSet
from .ngram_format import NgramMetadata


_VOLATILE_REPORT_FIELDS = frozenset(
    {"elapsed_seconds", "output_path", "python_version", "builder"}
)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()



def builder_source_sha256() -> str:
    """Hash builder source files with unambiguous record boundaries."""

    digest = hashlib.sha256()
    for path in sorted(
        Path(__file__).parent.glob("*.py"),
        key=lambda item: item.name.encode("utf-8"),
    ):
        encoded_name = path.name.encode("utf-8")
        data = path.read_bytes()
        digest.update(len(encoded_name).to_bytes(4, "little"))
        digest.update(encoded_name)
        digest.update(len(data).to_bytes(8, "little"))
        digest.update(data)
    return digest.hexdigest()


def source_records(paths: Iterable[Path], root: Path) -> list[dict[str, Any]]:
    root = Path(root)
    records: list[dict[str, Any]] = []
    for path in paths:
        path = Path(path)
        try:
            relative = path.relative_to(root).as_posix()
        except ValueError:
            relative = path.name
        digest = hashlib.sha256()
        size = 0
        with path.open("rb") as source:
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(chunk)
                size += len(chunk)
        records.append(
            {
                "path": relative,
                "sha256": digest.hexdigest(),
                "size_bytes": size,
            }
        )
    records.sort(key=lambda record: record["path"].encode("utf-8"))
    return records


def verify_source_records(
    paths: Iterable[Path], root: Path, expected: list[dict[str, Any]]
) -> None:
    if source_records(paths, root) != expected:
        raise ValueError("corpus changed during build; retry with an immutable input snapshot")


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
        "report_version": 2,
        "builder": {
            "version": "0.3-resource-pipeline",
            "source_sha256": builder_source_sha256(),
            "platform": platform.platform(),
        },
        "normalization_changes": raw_counts.changed_line_count,
        "discarded_tokens": raw_counts.discarded_token_count,
        "empty_lines": raw_counts.empty_line_count,
        "rejected_lines": 0,
        "spill_runs": raw_counts.spill_run_count + retained_counts.spill_run_count,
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
            "trigrams_before_min_count": len(retained_counts.trigram),
            "trigrams": metadata.trigram_count,
            "bigrams_before_min_count": len(retained_counts.bigram),
            "vocabulary_pruned": len(raw_counts.unigram) - metadata.vocabulary_count,
            "unigram_low_frequency_removed": sum(
                count < parameters["min_unigram_count"]
                for count in raw_counts.unigram.values()
            ),
            "vocabulary_cap_removed": max(
                0,
                sum(
                    count >= parameters["min_unigram_count"]
                    for count in raw_counts.unigram.values()
                )
                - metadata.vocabulary_count,
            ),
            "bigrams_min_count_removed": (
                len(retained_counts.bigram) - metadata.bigram_count
            ),
            "trigrams_min_count_removed": (
                len(retained_counts.trigram) - metadata.trigram_count
            ),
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

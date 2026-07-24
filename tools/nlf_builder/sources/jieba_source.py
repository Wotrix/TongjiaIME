"""Reader for Jieba word-frequency-tag dictionaries."""

from __future__ import annotations

from pathlib import Path

from cleaner import SkippedRecord, parse_positive_frequency
from sources.common import SourceEntry


def _skip(
    skipped: list[SkippedRecord],
    source_path: Path,
    line_number: int,
    raw_line: str,
    reason: str,
) -> None:
    skipped.append(
        SkippedRecord("core", source_path.name, line_number, raw_line, reason)
    )


def read_jieba(
    source_path: Path,
    skipped: list[SkippedRecord],
) -> list[SourceEntry]:
    """Read Jieba `word frequency [tag]` rows."""

    entries: list[SourceEntry] = []
    with source_path.open("r", encoding="utf-8-sig", newline="") as source:
        for line_number, line in enumerate(source, start=1):
            raw_line = line.rstrip("\r\n")
            stripped = raw_line.strip()
            if not stripped or stripped.startswith("#"):
                continue

            columns = stripped.split()
            if len(columns) < 2:
                _skip(
                    skipped,
                    source_path,
                    line_number,
                    raw_line,
                    "expected Jieba word frequency [tag]",
                )
                continue

            frequency = parse_positive_frequency(columns[1])
            if frequency is None:
                _skip(
                    skipped,
                    source_path,
                    line_number,
                    raw_line,
                    "frequency must be a positive integer",
                )
                continue

            tag = columns[2] if len(columns) >= 3 else None
            entries.append(SourceEntry(columns[0], frequency, "jieba", tag))

    return entries

"""Reader for the pinned THUOCL word-tab-frequency files."""

from __future__ import annotations

from collections.abc import Iterator
from pathlib import Path

from cleaner import SkippedRecord, parse_positive_frequency
from sources.common import SourceEntry


def iter_thuocl_source(
    source_path: Path,
    tag: str,
    skipped: list[SkippedRecord],
) -> Iterator[tuple[int, str, SourceEntry]]:
    """Yield THUOCL entries with separate provenance for diagnostics."""

    dataset = "tech" if tag == "tech" else "core"
    with source_path.open("r", encoding="utf-8-sig", newline="") as source:
        for line_number, line in enumerate(source, start=1):
            raw_line = line.rstrip("\r\n")
            if not raw_line.strip():
                continue

            columns = raw_line.split("\t")
            if len(columns) != 2:
                skipped.append(
                    SkippedRecord(
                        dataset,
                        source_path.name,
                        line_number,
                        raw_line,
                        "expected THUOCL word<TAB>frequency",
                    )
                )
                continue

            frequency = parse_positive_frequency(columns[1])
            if frequency is None:
                skipped.append(
                    SkippedRecord(
                        dataset,
                        source_path.name,
                        line_number,
                        raw_line,
                        "frequency must be a positive integer",
                    )
                )
                continue

            yield (
                line_number,
                raw_line,
                SourceEntry(columns[0].strip(), frequency, "thuocl", tag),
            )


def read_thuocl_source(
    source_path: Path,
    tag: str,
    skipped: list[SkippedRecord],
) -> list[SourceEntry]:
    """Read one THUOCL category without cleaning words or generating pinyin."""

    return [
        entry
        for _, _, entry in iter_thuocl_source(source_path, tag, skipped)
    ]

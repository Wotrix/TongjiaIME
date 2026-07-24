"""Reader for common Rime dictionary YAML data sections."""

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


def read_rime(
    source_path: Path,
    skipped: list[SkippedRecord],
    default_frequency: int = 1,
) -> list[SourceEntry]:
    """Read Rime rows as word/frequency entries without using their code column."""

    if parse_positive_frequency(str(default_frequency)) is None:
        raise ValueError("default_frequency must be a positive uint32 integer")

    entries: list[SourceEntry] = []
    in_yaml_header = False
    with source_path.open("r", encoding="utf-8-sig", newline="") as source:
        for line_number, line in enumerate(source, start=1):
            raw_line = line.rstrip("\r\n")
            stripped = raw_line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            if stripped == "---":
                in_yaml_header = True
                continue
            if in_yaml_header:
                if stripped == "...":
                    in_yaml_header = False
                continue

            columns = raw_line.split("\t")
            word = columns[0].strip()
            if not word:
                _skip(skipped, source_path, line_number, raw_line, "word must not be empty")
                continue

            frequency = default_frequency
            frequency_column = None
            if len(columns) >= 3 and columns[2].strip():
                frequency_column = columns[2]
            elif len(columns) == 2 and columns[1].strip():
                parsed_second_column = parse_positive_frequency(columns[1])
                if parsed_second_column is not None:
                    frequency = parsed_second_column

            if frequency_column is not None:
                parsed_frequency = parse_positive_frequency(frequency_column)
                if parsed_frequency is None:
                    _skip(
                        skipped,
                        source_path,
                        line_number,
                        raw_line,
                        "frequency must be a positive integer",
                    )
                    continue
                frequency = parsed_frequency

            entries.append(SourceEntry(word, frequency, "rime"))

    return entries

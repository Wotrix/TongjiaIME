"""Strict NLF v1 to current NianIME runtime dictionary exporter."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

from cleaner import is_chinese_word, is_valid_pinyin, parse_positive_frequency


VALID_TAGS = frozenset({"common", "place", "history", "idiom", "tech"})


@dataclass(frozen=True, slots=True)
class ParsedNlfEntry:
    word: str
    pinyin: tuple[str, ...]
    frequency: int
    tag: str


def parse_nlf_line(line: str, line_number: int) -> ParsedNlfEntry:
    """Parse and validate one exact four-column NLF v1 row."""

    columns = line.rstrip("\r\n").split("\t")
    if len(columns) != 4:
        raise ValueError(f"line {line_number}: expected 4 tab-separated columns")

    word, pinyin_text, frequency_text, tag = columns
    if not is_chinese_word(word):
        raise ValueError(f"line {line_number}: invalid Chinese word")

    pinyin = tuple(pinyin_text.split(" "))
    if not is_valid_pinyin(pinyin, expected_count=len(word)):
        raise ValueError(f"line {line_number}: invalid pinyin")

    frequency = parse_positive_frequency(frequency_text)
    if frequency is None:
        raise ValueError(f"line {line_number}: frequency must be a positive integer")
    if tag not in VALID_TAGS:
        raise ValueError(f"line {line_number}: unsupported tag '{tag}'")

    return ParsedNlfEntry(word, pinyin, frequency, tag)


def is_runtime_line_compatible(line: str) -> bool:
    """Check the token contract consumed by the existing C++ text loader."""

    tokens = line.split()
    if len(tokens) < 3:
        return False
    word = tokens[0]
    pinyin = tuple(tokens[1:-1])
    return (
        is_chinese_word(word)
        and is_valid_pinyin(pinyin, expected_count=len(word))
        and parse_positive_frequency(tokens[-1]) is not None
    )


def export_runtime(source_path: Path, output_path: Path) -> int:
    """Export NLF v1 rows while removing the tag column only."""

    runtime_lines: list[str] = []
    with source_path.open("r", encoding="utf-8", newline="") as source:
        for line_number, line in enumerate(source, start=1):
            entry = parse_nlf_line(line, line_number)
            runtime_line = " ".join(
                (entry.word, *entry.pinyin, str(entry.frequency))
            )
            if not is_runtime_line_compatible(runtime_line):
                raise ValueError(
                    f"line {line_number}: exported row violates runtime loader contract"
                )
            runtime_lines.append(runtime_line)

    output_path.parent.mkdir(parents=True, exist_ok=True)
    content = "\n".join(runtime_lines)
    if runtime_lines:
        content += "\n"
    output_path.write_text(content, encoding="utf-8", newline="\n")
    return len(runtime_lines)


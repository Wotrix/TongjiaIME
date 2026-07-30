"""Build deterministic NLF v1 and runtime dictionaries from local sources."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Iterable, Sequence

from cleaner import (
    SkippedRecord,
    is_chinese_word,
    is_valid_pinyin,
    parse_positive_frequency,
)
from exporter import export_runtime
from merge_policy import merge_source_entries
from pinyin_converter import to_pinyin_syllables
from sources import SourceEntry, read_jieba, read_rime
from sources.thuocl_source import iter_thuocl_source


TAG_PRIORITY = {
    "common": 0,
    "place": 1,
    "history": 2,
    "idiom": 3,
    "tech": 4,
}

CORE_SOURCES = (
    ("THUOCL_diming.txt", "place"),
    ("THUOCL_lishimingren.txt", "history"),
    ("THUOCL_chengyu.txt", "idiom"),
)
TECH_SOURCES = (("THUOCL_IT.txt", "tech"),)


@dataclass(frozen=True, slots=True)
class NlfEntry:
    word: str
    pinyin: tuple[str, ...]
    frequency: int
    tag: str


@dataclass(frozen=True, slots=True)
class BuildSummary:
    source_entries: int
    core_entries: int
    tech_entries: int
    skipped_entries: int
    duplicate_entries: int
    source_counts: tuple[tuple[str, int], ...] = ()


def _skip(
    skipped: list[SkippedRecord],
    dataset: str,
    source: Path,
    line_number: int,
    raw_line: str,
    reason: str,
) -> None:
    skipped.append(SkippedRecord(dataset, source.name, line_number, raw_line, reason))


def read_core_seed(source_path: Path, skipped: list[SkippedRecord]) -> list[NlfEntry]:
    """Convert the existing runtime-format core dictionary to common NLF entries."""

    entries: list[NlfEntry] = []
    with source_path.open("r", encoding="utf-8-sig", newline="") as source:
        for line_number, line in enumerate(source, start=1):
            raw_line = line.rstrip("\r\n")
            stripped = raw_line.strip()
            if not stripped or stripped.startswith("#"):
                continue

            tokens = stripped.split()
            if len(tokens) < 3:
                _skip(
                    skipped,
                    "core",
                    source_path,
                    line_number,
                    raw_line,
                    "expected word, pinyin, frequency",
                )
                continue

            word = tokens[0]
            pinyin = tuple(tokens[1:-1])
            frequency = parse_positive_frequency(tokens[-1])
            if frequency is None:
                _skip(
                    skipped,
                    "core",
                    source_path,
                    line_number,
                    raw_line,
                    "frequency must be a positive integer",
                )
                continue
            if not is_chinese_word(word):
                _skip(
                    skipped,
                    "core",
                    source_path,
                    line_number,
                    raw_line,
                    "word must contain only Chinese characters",
                )
                continue
            if not is_valid_pinyin(pinyin, expected_count=len(word)):
                _skip(skipped, "core", source_path, line_number, raw_line, "invalid pinyin")
                continue

            entries.append(NlfEntry(word, pinyin, frequency, "common"))
    return entries


def read_thuocl(
    source_path: Path,
    tag: str,
    skipped: list[SkippedRecord],
    pinyin_fn: Callable[[str], tuple[str, ...]] = to_pinyin_syllables,
) -> list[NlfEntry]:
    """Convert one official THUOCL word-tab-frequency category."""

    if tag not in TAG_PRIORITY:
        raise ValueError(f"unsupported tag: {tag}")

    dataset = "tech" if tag == "tech" else "core"
    entries: list[NlfEntry] = []
    for line_number, raw_line, source_entry in iter_thuocl_source(
        source_path, tag, skipped
    ):
        word = source_entry.word
        if not is_chinese_word(word):
            _skip(
                skipped,
                dataset,
                source_path,
                line_number,
                raw_line,
                "word must contain only Chinese characters",
            )
            continue

        try:
            pinyin = pinyin_fn(word)
        except ValueError as error:
            _skip(
                skipped,
                dataset,
                source_path,
                line_number,
                raw_line,
                str(error),
            )
            continue
        if not is_valid_pinyin(pinyin, expected_count=len(word)):
            _skip(
                skipped,
                dataset,
                source_path,
                line_number,
                raw_line,
                "invalid pinyin",
            )
            continue

        entries.append(NlfEntry(word, pinyin, source_entry.frequency, tag))
    return entries


def merge_entries(entries: Iterable[NlfEntry]) -> list[NlfEntry]:
    """Deduplicate by word, preferring frequency then stable tag/pinyin order."""

    selected: dict[str, NlfEntry] = {}
    for entry in entries:
        current = selected.get(entry.word)
        candidate_key = (-entry.frequency, TAG_PRIORITY[entry.tag], entry.pinyin)
        if current is None:
            selected[entry.word] = entry
            continue
        current_key = (-current.frequency, TAG_PRIORITY[current.tag], current.pinyin)
        if candidate_key < current_key:
            selected[entry.word] = entry

    return list(selected.values())


def _sort_entries(entries: Iterable[NlfEntry]) -> list[NlfEntry]:
    return sorted(entries, key=lambda item: (-item.frequency, item.word, item.pinyin, item.tag))


def write_nlf(output_path: Path, entries: Iterable[NlfEntry]) -> int:
    """Write normalized NLF v1 as UTF-8/LF with a fixed trailing newline."""

    ordered = _sort_entries(entries)
    lines = [
        "\t".join(
            (entry.word, " ".join(entry.pinyin), str(entry.frequency), entry.tag)
        )
        for entry in ordered
    ]
    content = "\n".join(lines)
    if lines:
        content += "\n"
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_text(content, encoding="utf-8", newline="\n")
    return len(lines)


def _write_skipped(output_path: Path, skipped: Sequence[SkippedRecord]) -> None:
    rows = ["dataset\tsource\tline\traw\treason"]
    rows.extend(record.to_tsv_row() for record in skipped)
    output_path.write_text("\n".join(rows) + "\n", encoding="utf-8", newline="\n")


def _normalize_additional_entries(
    entries: Iterable[SourceEntry],
    skipped: list[SkippedRecord],
) -> list[SourceEntry]:
    normalized: list[SourceEntry] = []
    for entry in entries:
        if not is_chinese_word(entry.word):
            skipped.append(
                SkippedRecord(
                    "core",
                    entry.source,
                    0,
                    entry.word,
                    "word must contain only Chinese characters",
                )
            )
            continue
        normalized.append(
            SourceEntry(entry.word, entry.frequency, entry.source, "common")
        )
    return normalized


def _merge_additional_core_sources(
    base_entries: Sequence[NlfEntry],
    additional_entries: Sequence[SourceEntry],
    skipped: list[SkippedRecord],
) -> list[NlfEntry]:
    base_pinyin = {entry.word: entry.pinyin for entry in base_entries}
    source_entries = [
        SourceEntry(
            entry.word,
            entry.frequency,
            "seed" if entry.tag == "common" else "thuocl",
            entry.tag,
        )
        for entry in base_entries
    ]
    source_entries.extend(additional_entries)

    merged_entries: list[NlfEntry] = []
    for entry in merge_source_entries(source_entries):
        pinyin = base_pinyin.get(entry.word)
        if pinyin is None:
            try:
                pinyin = to_pinyin_syllables(entry.word)
            except ValueError as error:
                skipped.append(
                    SkippedRecord("core", entry.source, 0, entry.word, str(error))
                )
                continue
        tag = entry.tag if entry.tag in TAG_PRIORITY else "common"
        merged_entries.append(NlfEntry(entry.word, pinyin, entry.frequency, tag))
    return merged_entries


def _require_sources(
    seed_path: Path,
    thuocl_source_dir: Path,
    sources: Sequence[str] = ("thuocl",),
    rime_sources: Sequence[Path] = (),
    jieba_sources: Sequence[Path] = (),
) -> None:
    selected = set(sources)
    unsupported = selected.difference({"thuocl", "rime", "jieba"})
    if unsupported:
        raise ValueError(
            f"unsupported dictionary sources: {', '.join(sorted(unsupported))}"
        )
    if "rime" in selected and not rime_sources:
        raise ValueError("rime source selected; provide at least one --rime-source path")
    if "jieba" in selected and not jieba_sources:
        raise ValueError(
            "jieba source selected; provide at least one --jieba-source path"
        )

    required = [seed_path]
    if "thuocl" in selected:
        required.extend(
            thuocl_source_dir / filename
            for filename, _ in CORE_SOURCES + TECH_SOURCES
        )
    if "rime" in selected:
        required.extend(rime_sources)
    if "jieba" in selected:
        required.extend(jieba_sources)
    missing = [path.resolve() for path in required if not path.is_file()]
    if missing:
        formatted = "\n".join(f"  - {path}" for path in missing)
        raise FileNotFoundError(f"required dictionary source files are missing:\n{formatted}")


def build_dictionaries(
    seed_path: Path,
    thuocl_source_dir: Path,
    output_dir: Path,
    sources: Sequence[str] = ("thuocl",),
    rime_sources: Sequence[Path] = (),
    jieba_sources: Sequence[Path] = (),
) -> BuildSummary:
    """Build core/tech NLF and runtime dictionaries plus a skipped report."""

    selected_sources = tuple(dict.fromkeys(sources))
    _require_sources(
        seed_path,
        thuocl_source_dir,
        selected_sources,
        rime_sources,
        jieba_sources,
    )
    output_dir.mkdir(parents=True, exist_ok=True)
    skipped: list[SkippedRecord] = []
    source_counts: dict[str, int] = {}

    core_source_entries = read_core_seed(seed_path, skipped)
    source_counts["seed"] = len(core_source_entries)

    tech_source_entries: list[NlfEntry] = []
    if "thuocl" in selected_sources:
        thuocl_count = 0
        for filename, tag in CORE_SOURCES:
            entries = read_thuocl(thuocl_source_dir / filename, tag, skipped)
            thuocl_count += len(entries)
            core_source_entries.extend(entries)
        for filename, tag in TECH_SOURCES:
            entries = read_thuocl(thuocl_source_dir / filename, tag, skipped)
            thuocl_count += len(entries)
            tech_source_entries.extend(entries)
        source_counts["thuocl"] = thuocl_count

    core_entries = merge_entries(core_source_entries)
    tech_entries = merge_entries(tech_source_entries)
    additional_entries: list[SourceEntry] = []

    if "rime" in selected_sources:
        rime_entries: list[SourceEntry] = []
        for source_path in rime_sources:
            rime_entries.extend(read_rime(source_path, skipped))
        rime_entries = _normalize_additional_entries(rime_entries, skipped)
        source_counts["rime"] = len(rime_entries)
        additional_entries.extend(rime_entries)

    if "jieba" in selected_sources:
        jieba_entries: list[SourceEntry] = []
        for source_path in jieba_sources:
            jieba_entries.extend(read_jieba(source_path, skipped))
        jieba_entries = _normalize_additional_entries(jieba_entries, skipped)
        source_counts["jieba"] = len(jieba_entries)
        additional_entries.extend(jieba_entries)

    if additional_entries:
        core_entries = _merge_additional_core_sources(
            core_source_entries, additional_entries, skipped
        )

    source_count = sum(source_counts.values())
    duplicate_count = source_count - len(core_entries) - len(tech_entries)

    core_nlf = output_dir / "core.nlf"
    tech_nlf = output_dir / "tech.nlf"
    write_nlf(core_nlf, core_entries)
    write_nlf(tech_nlf, tech_entries)
    export_runtime(core_nlf, output_dir / "core.dict")
    export_runtime(tech_nlf, output_dir / "tech.dict")
    _write_skipped(output_dir / "skipped.tsv", skipped)

    return BuildSummary(
        source_entries=source_count,
        core_entries=len(core_entries),
        tech_entries=len(tech_entries),
        skipped_entries=len(skipped),
        duplicate_entries=duplicate_count,
        source_counts=tuple(sorted(source_counts.items())),
    )


def _repo_root() -> Path:
    return Path(__file__).resolve().parents[2]


def _parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    root = _repo_root()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=Path, default=root / "data" / "seed.dict")
    parser.add_argument(
        "--sources",
        nargs="+",
        choices=("rime", "jieba", "thuocl"),
        default=("thuocl",),
        help="dictionary adapters to include",
    )
    parser.add_argument(
        "--thuocl-source",
        type=Path,
        default=root / "third_party" / "THUOCL" / "source" / "data",
    )
    parser.add_argument(
        "--rime-source",
        dest="rime_sources",
        action="append",
        type=Path,
        default=[],
        help="Rime .dict.yaml path; may be repeated",
    )
    parser.add_argument(
        "--jieba-source",
        dest="jieba_sources",
        action="append",
        type=Path,
        default=[],
        help="Jieba dictionary path; may be repeated",
    )
    parser.add_argument(
        "--output-dir",
        "--output",
        dest="output_dir",
        type=Path,
        default=root / "data" / "generated",
    )
    args = parser.parse_args(argv)
    args.sources = tuple(dict.fromkeys(args.sources))
    args.rime_sources = tuple(args.rime_sources)
    args.jieba_sources = tuple(args.jieba_sources)
    return args


def main(argv: Sequence[str] | None = None) -> int:
    args = _parse_args(argv)
    summary = build_dictionaries(
        args.seed,
        args.thuocl_source,
        args.output_dir,
        sources=args.sources,
        rime_sources=args.rime_sources,
        jieba_sources=args.jieba_sources,
    )
    print(f"valid source entries: {summary.source_entries}")
    print(
        "source counts: "
        + ", ".join(f"{source}={count}" for source, count in summary.source_counts)
    )
    print(f"core entries: {summary.core_entries}")
    print(f"tech entries: {summary.tech_entries}")
    print(f"duplicates removed: {summary.duplicate_entries}")
    print(f"skipped entries: {summary.skipped_entries}")
    print(f"output directory: {args.output_dir.resolve()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

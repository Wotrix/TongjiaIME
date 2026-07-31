from __future__ import annotations

import argparse
import html
import json
from pathlib import Path
import re
from typing import Final


SOURCE_ORDER: Final[tuple[str, ...]] = (
    "custom_phrase_dict_data.txt",
    "Temreg_dict_data.txt",
    "lmeee_dict_data.txt",
    "sougou_dict_data.txt",
    "A_kaomoji_dict_data.txt",
)
REPORT_SOURCE_ORDER: Final[tuple[str, ...]] = (
    "A_kaomoji_dict_data.txt",
    "custom_phrase_dict_data.txt",
    "lmeee_dict_data.txt",
    "sougou_dict_data.txt",
    "Temreg_dict_data.txt",
)
ASCII_PINYIN_PATTERN: Final[re.Pattern[str]] = re.compile(r"[A-Za-z ]+")
CUSTOM_SEPARATOR: Final[re.Pattern[str]] = re.compile(r"\s{2,}")
LMEEE_EXPRESSION_PATTERN: Final[re.Pattern[str]] = re.compile(r"<p>(.*?)</p>", re.DOTALL)
LMEEE_TRIGGER_PATTERN: Final[re.Pattern[str]] = re.compile(r'data-desc="(.*?)"', re.DOTALL)
SOUGOU_EXPRESSION_PATTERN: Final[re.Pattern[str]] = re.compile(
    r"\bywz_content\b[^>]*>(.*?)</div>", re.DOTALL
)
SOUGOU_TRIGGER_PATTERN: Final[re.Pattern[str]] = re.compile(r"输入文字：(.*?)</div>", re.DOTALL)
REPORT_FILENAME: Final[str] = "expression_import_report.json"
REVIEW_FILENAME: Final[str] = "expression_review.json"


def _normalize_pinyin(trigger: str) -> str:
    return " ".join(trigger.lower().split())


def _pinyin_if_ascii(trigger: str) -> str:
    if trigger and ASCII_PINYIN_PATTERN.fullmatch(trigger):
        return _normalize_pinyin(trigger)
    return ""


def _unescape_and_strip(value: str) -> str:
    return html.unescape(value).strip()


def _record(source: str, original: str, expression: str, trigger: str, pinyin: str) -> dict[str, str]:
    return {
        "source": source,
        "original": original,
        "expression": expression,
        "trigger": trigger,
        "pinyin": pinyin,
    }


def _parse_custom_phrase(source: str, line: str) -> dict[str, str]:
    components = CUSTOM_SEPARATOR.split(line.strip())
    trigger = components[0].strip() if components else ""
    expression = components[-1].strip() if components else ""
    return _record(source, line, expression, trigger, _normalize_pinyin(trigger))


def _parse_temreg(source: str, line: str) -> dict[str, str]:
    columns = [column.strip() for column in line.split("\t") if column.strip()]
    expression = columns[0] if columns else ""
    trigger = columns[1] if len(columns) > 1 else ""
    return _record(source, line, expression, trigger, _pinyin_if_ascii(trigger))


def _parse_markup(
    source: str,
    line: str,
    expression_pattern: re.Pattern[str],
    trigger_pattern: re.Pattern[str],
) -> dict[str, str]:
    expression_match = expression_pattern.search(line)
    trigger_match = trigger_pattern.search(line)
    expression = _unescape_and_strip(expression_match.group(1)) if expression_match else ""
    trigger = _unescape_and_strip(trigger_match.group(1)) if trigger_match else ""
    return _record(source, line, expression, trigger, _pinyin_if_ascii(trigger))


def _parse_kaomoji(source: str, line: str) -> dict[str, str]:
    return _record(source, line, line.strip(), "", "")


def parse_source(path: Path) -> list[dict[str, str]]:
    """Parse one approved external source without reading any other file."""
    source = path.name
    if source not in SOURCE_ORDER:
        raise ValueError(f"Unsupported external source: {source}")

    records: list[dict[str, str]] = []
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip():
            continue
        if source == "custom_phrase_dict_data.txt":
            records.append(_parse_custom_phrase(source, line))
        elif source == "Temreg_dict_data.txt":
            records.append(_parse_temreg(source, line))
        elif source == "lmeee_dict_data.txt":
            records.append(
                _parse_markup(source, line, LMEEE_EXPRESSION_PATTERN, LMEEE_TRIGGER_PATTERN)
            )
        elif source == "sougou_dict_data.txt":
            records.append(
                _parse_markup(source, line, SOUGOU_EXPRESSION_PATTERN, SOUGOU_TRIGGER_PATTERN)
            )
        else:
            records.append(_parse_kaomoji(source, line))
    return records


def load_existing_kaomoji(path: Path) -> set[str]:
    """Read expression values from the supplied production dictionary only."""
    expressions: set[str] = set()
    lines = path.read_text(encoding="utf-8-sig").splitlines()
    for line in lines[1:]:
        if not line.strip():
            continue
        columns = line.split("\t")
        if len(columns) > 1 and columns[1].strip():
            expressions.add(columns[1].strip())
    return expressions


def _review_reason(record: dict[str, object]) -> str:
    if not record["trigger"]:
        return "missing_trigger"

    reasons: list[str] = []
    if not record["pinyin"]:
        reasons.append("non_pinyin_trigger")
    if record["duplicate_source_record"]:
        reasons.append("duplicate_source_record")
    if record["already_in_production_dictionary"]:
        reasons.append("already_in_production_dictionary")
    return ";".join(reasons)


def build_audit(input_dir: Path, existing_kaomoji: Path) -> tuple[dict, list[dict]]:
    """Build a deterministic, review-only audit of the five approved sources."""
    source_paths = {name: input_dir / name for name in SOURCE_ORDER}
    for name in SOURCE_ORDER:
        if not source_paths[name].is_file():
            raise FileNotFoundError(f"Required external source is missing: {source_paths[name]}")

    existing_expressions = load_existing_kaomoji(existing_kaomoji)
    source_counts = {
        name: {"raw_records": 0, "parseable_records": 0} for name in REPORT_SOURCE_ORDER
    }
    total_raw_records = 0
    total_parseable_records = 0
    conflicts = 0
    unique_records: dict[str, dict[str, object]] = {}

    for name in SOURCE_ORDER:
        records = parse_source(source_paths[name])
        source_counts[name]["raw_records"] = len(records)
        total_raw_records += len(records)
        for record in records:
            expression = record["expression"]
            if not expression:
                continue
            source_counts[name]["parseable_records"] += 1
            total_parseable_records += 1
            if expression in unique_records:
                conflicts += 1
                unique_records[expression]["duplicate_source_record"] = True
                continue
            unique_records[expression] = {
                **record,
                "duplicate_source_record": False,
                "already_in_production_dictionary": expression in existing_expressions,
            }

    review: list[dict] = []
    missing_trigger = 0
    new_expressions = 0
    for record in unique_records.values():
        if not record["trigger"]:
            missing_trigger += 1
        if not record["already_in_production_dictionary"]:
            new_expressions += 1
        review.append(
            {
                "source": record["source"],
                "original": record["original"],
                "expression": record["expression"],
                "trigger": record["trigger"],
                "pinyin": record["pinyin"],
                "category": "unclassified",
                "need_review": True,
                "reason": _review_reason(record),
            }
        )

    report = {
        "schema_version": 1,
        "sources": source_counts,
        "totals": {
            "raw_records": total_raw_records,
            "parseable_records": total_parseable_records,
            "unique_expressions": len(unique_records),
            "new_expressions": new_expressions,
            "conflicts": conflicts,
            "missing_trigger": missing_trigger,
        },
    }
    return report, review


def _write_json(path: Path, value: object) -> None:
    path.write_text(
        json.dumps(value, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )


def write_audit(output_dir: Path, report: dict, review: list[dict]) -> None:
    """Write the two permitted deterministic JSON audit artifacts."""
    output_dir.mkdir(parents=True, exist_ok=True)
    _write_json(output_dir / REPORT_FILENAME, report)
    _write_json(output_dir / REVIEW_FILENAME, review)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Create a read-only audit of approved external kaomoji sources."
    )
    parser.add_argument("--input-dir", type=Path, required=True)
    parser.add_argument("--existing-kaomoji", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args()

    try:
        report, review = build_audit(args.input_dir, args.existing_kaomoji)
    except (FileNotFoundError, ValueError) as error:
        parser.error(str(error))
    write_audit(args.output_dir, report, review)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

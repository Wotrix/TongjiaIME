#!/usr/bin/env python3
"""Formal reproducible corpus-to-.ngram build pipeline."""

import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import sys
import tempfile
import time
from typing import Any

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ngram_builder.counter import count_corpus, discover_inputs
from tools.ngram_builder.ngram_format import NgramMetadata, compile_ngram, validate_ngram
from tools.ngram_builder.probability import calculate_probabilities, select_vocabulary
from tools.ngram_builder.report import create_report, report_bytes, source_records
from tools.ngram_builder.tokenizer import PretokenizedTokenizer, SimpleChineseTokenizer, Tokenizer


@dataclass(frozen=True)
class BuildConfig:
    input_path: Path
    output_path: Path
    order: int = 3
    min_unigram_count: int = 1
    min_bigram_count: int = 1
    min_trigram_count: int = 1
    max_vocabulary: int = 0
    max_count_entries: int = 1_000_000
    work_dir: Path | None = None
    tokenizer_name: str = "pretokenized"


@dataclass(frozen=True)
class BuildResult:
    metadata: NgramMetadata
    output_path: Path
    report_path: Path
    report: dict[str, Any]


def _validate_config(config: BuildConfig) -> None:
    if config.order not in (1, 2, 3):
        raise ValueError("order must be 1, 2, or 3")
    if min(
        config.min_unigram_count,
        config.min_bigram_count,
        config.min_trigram_count,
        config.max_count_entries,
    ) < 1:
        raise ValueError("minimum counts and max-count-entries must be positive")
    if config.max_vocabulary < 0:
        raise ValueError("max-vocabulary cannot be negative")
    if config.tokenizer_name not in ("pretokenized", "simple"):
        raise ValueError("tokenizer must be 'pretokenized' or 'simple'")


def _tokenizer(name: str) -> Tokenizer:
    if name == "pretokenized":
        return PretokenizedTokenizer()
    return SimpleChineseTokenizer()


def _stage_file(path: Path, data: bytes) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor, temporary_name = tempfile.mkstemp(
        prefix=f".{path.name}.",
        suffix=".tmp",
        dir=path.parent,
    )
    temporary_path = Path(temporary_name)
    try:
        with os.fdopen(descriptor, "wb") as output:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
    except Exception:
        temporary_path.unlink(missing_ok=True)
        raise
    return temporary_path


def build_model(config: BuildConfig) -> BuildResult:
    """Build and atomically publish one model plus its external report."""

    started = time.perf_counter()
    _validate_config(config)
    input_path = Path(config.input_path)
    output_path = Path(config.output_path)
    paths = discover_inputs(input_path)
    if not paths:
        raise ValueError("corpus contains no .txt input files")
    root = input_path if input_path.is_dir() else input_path.parent
    tokenizer = _tokenizer(config.tokenizer_name)

    raw_counts = count_corpus(
        paths,
        root,
        tokenizer,
        order=1,
        max_count_entries=config.max_count_entries,
        work_dir=config.work_dir,
    )
    vocabulary = select_vocabulary(
        raw_counts.unigram,
        min_count=config.min_unigram_count,
        max_vocabulary=config.max_vocabulary,
    )
    if not vocabulary:
        raise ValueError("corpus contains no tokens after vocabulary pruning")

    retained_counts = count_corpus(
        paths,
        root,
        tokenizer,
        order=config.order,
        selected_vocabulary=set(vocabulary),
        max_count_entries=config.max_count_entries,
        work_dir=config.work_dir,
    )
    tables = calculate_probabilities(
        retained_counts,
        order=config.order,
        min_bigram_count=config.min_bigram_count,
        min_trigram_count=config.min_trigram_count,
    )
    model_data = compile_ngram(vocabulary, tables, config.order)
    metadata = validate_ngram(model_data)

    parameters = {
        "order": config.order,
        "min_unigram_count": config.min_unigram_count,
        "min_bigram_count": config.min_bigram_count,
        "min_trigram_count": config.min_trigram_count,
        "max_vocabulary": config.max_vocabulary,
        "max_count_entries": config.max_count_entries,
        "tokenizer": config.tokenizer_name,
    }
    report = create_report(
        output_path=output_path,
        parameters=parameters,
        sources=source_records(paths, root),
        raw_counts=raw_counts,
        retained_counts=retained_counts,
        metadata=metadata,
        model_data=model_data,
        elapsed_seconds=time.perf_counter() - started,
    )
    report_path = Path(str(output_path) + ".report.json")
    model_temporary: Path | None = None
    report_temporary: Path | None = None
    try:
        model_temporary = _stage_file(output_path, model_data)
        report_temporary = _stage_file(report_path, report_bytes(report))
        validate_ngram(model_temporary.read_bytes())
        os.replace(model_temporary, output_path)
        model_temporary = None
        os.replace(report_temporary, report_path)
        report_temporary = None
    finally:
        if model_temporary is not None:
            model_temporary.unlink(missing_ok=True)
        if report_temporary is not None:
            report_temporary.unlink(missing_ok=True)

    return BuildResult(metadata, output_path, report_path, report)


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", required=True, type=Path, dest="input_path")
    parser.add_argument("--output", required=True, type=Path, dest="output_path")
    parser.add_argument("--order", type=int, choices=(1, 2, 3), default=3)
    parser.add_argument("--min-unigram-count", type=int, default=1)
    parser.add_argument("--min-bigram-count", type=int, default=1)
    parser.add_argument("--min-trigram-count", type=int, default=1)
    parser.add_argument("--max-vocabulary", type=int, default=0)
    parser.add_argument("--max-count-entries", type=int, default=1_000_000)
    parser.add_argument("--work-dir", type=Path, default=None)
    parser.add_argument(
        "--tokenizer",
        choices=("pretokenized", "simple"),
        default="pretokenized",
        dest="tokenizer_name",
    )
    return parser


def main() -> None:
    parser = _parser()
    args = parser.parse_args()
    try:
        result = build_model(BuildConfig(**vars(args)))
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(
        f"wrote {result.output_path} "
        f"({result.metadata.file_size} bytes, sha256={result.report['whole_file_sha256']})"
    )
    print(f"report: {result.report_path}")


if __name__ == "__main__":
    main()

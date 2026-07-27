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
from tools.ngram_builder.ngram_format import (
    NgramMetadata,
    compile_ngram,
    validate_ngram,
)
from tools.ngram_builder.probability import calculate_probabilities, select_vocabulary
from tools.ngram_builder.report import (
    create_report,
    report_bytes,
    source_records,
    verify_source_records,
)
from tools.ngram_builder.tokenizer import (
    PretokenizedTokenizer,
    SimpleChineseTokenizer,
    Tokenizer,
)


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
    max_model_entries: int = 5_000_000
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
        config.max_model_entries,
    ) < 1:
        raise ValueError(
            "minimum counts, max-count-entries, and max-model-entries must be positive"
        )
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


def _validate_output_paths(paths: list[Path], input_path: Path, output_path: Path) -> None:
    resolved_inputs = {path.resolve() for path in paths}
    report_path = Path(str(output_path) + ".report.json")
    for target in (output_path, report_path):
        resolved = target.resolve()
        if resolved in resolved_inputs:
            raise ValueError(f"output path collides with corpus input: {target}")
        if input_path.is_dir() and target.suffix.lower() == ".txt":
            try:
                resolved.relative_to(input_path.resolve())
            except ValueError:
                pass
            else:
                raise ValueError("discoverable .txt output cannot be inside the corpus directory")


def _verify_sources(
    input_path: Path,
    paths: list[Path],
    root: Path,
    expected: list[dict[str, Any]],
) -> None:
    message = "corpus changed during build; retry with an immutable input snapshot"
    try:
        if discover_inputs(input_path) != paths:
            raise ValueError(message)
        verify_source_records(paths, root, expected)
    except OSError as error:
        raise ValueError(message) from error


def _backup_path(path: Path) -> Path:
    descriptor, name = tempfile.mkstemp(
        prefix=f".{path.name}.", suffix=".bak", dir=path.parent
    )
    os.close(descriptor)
    backup = Path(name)
    backup.unlink()
    return backup


def _publish_pair(
    model_temp: Path, output_path: Path, report_temp: Path, report_path: Path
) -> None:
    model_backup = _backup_path(output_path)
    report_backup = _backup_path(report_path)
    model_existed = output_path.exists()
    report_existed = report_path.exists()
    model_backed_up = False
    report_backed_up = False
    model_published = False
    report_published = False
    preserve_backups = False
    try:
        if model_existed:
            os.replace(output_path, model_backup)
            model_backed_up = True
        if report_existed:
            os.replace(report_path, report_backup)
            report_backed_up = True
        os.replace(model_temp, output_path)
        model_published = True
        os.replace(report_temp, report_path)
        report_published = True
    except Exception as publication_error:
        rollback_errors: list[tuple[str, Path, Exception]] = []
        rollback_steps = (
            ("model", model_backup, output_path, model_backed_up, model_published),
            ("report", report_backup, report_path, report_backed_up, report_published),
        )
        for name, backup, target, backed_up, published in rollback_steps:
            try:
                if backed_up:
                    os.replace(backup, target)
                elif published:
                    target.unlink(missing_ok=True)
            except Exception as rollback_error:
                rollback_errors.append((name, backup, rollback_error))
        if rollback_errors:
            preserve_backups = True
            recovery_paths = [
                str(path) for path in (model_backup, report_backup) if path.exists()
            ]
            details = "; ".join(
                f"{name}: {error}" for name, _, error in rollback_errors
            )
            recovery = ", ".join(recovery_paths) if recovery_paths else "none"
            raise RuntimeError(
                "publication failed and rollback was incomplete; "
                "manual recovery required; "
                f"preserved backups: {recovery}; rollback errors: {details}"
            ) from publication_error
        raise
    finally:
        if not preserve_backups:
            model_backup.unlink(missing_ok=True)
            report_backup.unlink(missing_ok=True)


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
    _validate_output_paths(paths, input_path, output_path)
    sources = source_records(paths, root)
    work_dir = config.work_dir or (output_path.parent / ".ngram-work")
    tokenizer = _tokenizer(config.tokenizer_name)

    raw_counts = count_corpus(
        paths,
        root,
        tokenizer,
        order=1,
        max_count_entries=config.max_count_entries,
        max_model_entries=config.max_model_entries,
        work_dir=work_dir,
    )
    _verify_sources(input_path, paths, root, sources)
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
        max_model_entries=config.max_model_entries,
        work_dir=work_dir,
    )
    _verify_sources(input_path, paths, root, sources)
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
        "max_model_entries": config.max_model_entries,
        "tokenizer": config.tokenizer_name,
    }
    report = create_report(
        output_path=output_path,
        parameters=parameters,
        sources=sources,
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
        _verify_sources(input_path, paths, root, sources)
        _publish_pair(model_temporary, output_path, report_temporary, report_path)
        model_temporary = None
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
    parser.add_argument("--max-model-entries", type=int, default=5_000_000)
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

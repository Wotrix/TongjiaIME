"""Deterministic corpus discovery and bounded-memory N-gram counting."""

from collections import Counter, deque
from dataclasses import dataclass, field
import heapq
import json
import os
from pathlib import Path
import shutil
import tempfile
from typing import AbstractSet, Iterable, Iterator, Mapping

from .cleaner import CleanResult, clean_line
from .tokenizer import Tokenizer


NgramKey = tuple[str, ...]


def _key_order(key: NgramKey) -> tuple[bytes, ...]:
    return tuple(part.encode("utf-8") for part in key)


@dataclass(frozen=True)
class CountSet:
    unigram: Mapping[str, int]
    bigram: Mapping[tuple[str, str], int]
    trigram: Mapping[tuple[str, str, str], int]
    sentence_count: int
    token_count: int
    changed_line_count: int = 0
    discarded_token_count: int = 0
    empty_line_count: int = 0
    spill_run_count: int = field(default=0, compare=False)


class _SpillCounter:
    def __init__(
        self,
        name: str,
        max_entries: int,
        max_result_entries: int,
        work_dir: Path | None,
    ) -> None:
        self._name = name
        self._max_entries = max_entries
        self._max_result_entries = max_result_entries
        self._work_dir = work_dir
        self._counts: Counter[NgramKey] = Counter()
        self._run_paths: list[Path] = []
        self._temporary_directory: Path | None = None
        self.spill_run_count = 0

    def add(self, key: NgramKey) -> None:
        self._counts[key] += 1
        if len(self._counts) >= self._max_entries:
            self._spill()

    def _spill(self) -> None:
        if not self._counts:
            return
        if self._temporary_directory is None:
            if self._work_dir is not None:
                self._work_dir.mkdir(parents=True, exist_ok=True)
            self._temporary_directory = Path(
                tempfile.mkdtemp(
                    prefix=f"nian-{self._name}-",
                    dir=self._work_dir,
                )
            )
        run_path = (
            self._temporary_directory / f"run-{len(self._run_paths):08d}.jsonl"
        )
        with run_path.open("w", encoding="utf-8", newline="\n") as output:
            for key, count in sorted(
                self._counts.items(), key=lambda item: _key_order(item[0])
            ):
                output.write(
                    json.dumps([list(key), count], ensure_ascii=False, separators=(",", ":"))
                )
                output.write("\n")
        self._run_paths.append(run_path)
        self.spill_run_count += 1
        self._counts.clear()

    @staticmethod
    def _read_run(path: Path) -> Iterator[tuple[NgramKey, int]]:
        with path.open("r", encoding="utf-8") as source:
            for line in source:
                key, count = json.loads(line)
                yield tuple(key), int(count)

    def cleanup(self) -> None:
        if self._temporary_directory is not None:
            shutil.rmtree(self._temporary_directory, ignore_errors=True)
            self._temporary_directory = None
        self._run_paths.clear()

    def finish(self) -> dict[NgramKey, int]:
        streams: list[Iterator[tuple[NgramKey, int]]] = []
        try:
            if not self._run_paths:
                if len(self._counts) > self._max_result_entries:
                    raise ValueError(f"{self._name} exceeds max model entries")
                return dict(
                    sorted(
                        self._counts.items(),
                        key=lambda item: _key_order(item[0]),
                    )
                )
            self._spill()
            streams = [self._read_run(path) for path in self._run_paths]
            merged = heapq.merge(*streams, key=lambda item: _key_order(item[0]))
            result: dict[NgramKey, int] = {}
            current_key: NgramKey | None = None
            current_count = 0
            for key, count in merged:
                if current_key is not None and key != current_key:
                    if len(result) >= self._max_result_entries:
                        raise ValueError(f"{self._name} exceeds max model entries")
                    result[current_key] = current_count
                    current_count = 0
                current_key = key
                current_count += count
            if current_key is not None:
                if len(result) >= self._max_result_entries:
                    raise ValueError(f"{self._name} exceeds max model entries")
                result[current_key] = current_count
            return result
        finally:
            for stream in streams:
                close = getattr(stream, "close", None)
                if close is not None:
                    close()
            self.cleanup()


def discover_inputs(path: Path) -> list[Path]:
    """Return input files ordered by normalized relative UTF-8 path."""

    path = Path(path)
    if path.is_file():
        return [path]
    if not path.is_dir():
        raise ValueError(f"input path does not exist: {path}")

    discovered: list[Path] = []
    for directory, directory_names, file_names in os.walk(path, followlinks=False):
        directory_names[:] = sorted(
            (
                name
                for name in directory_names
                if not (Path(directory) / name).is_symlink()
            ),
            key=lambda name: name.encode("utf-8"),
        )
        for file_name in sorted(file_names, key=lambda name: name.encode("utf-8")):
            candidate = Path(directory) / file_name
            if candidate.suffix.lower() == ".txt" and not candidate.is_symlink():
                discovered.append(candidate)
    return sorted(
        discovered,
        key=lambda candidate: candidate.relative_to(path).as_posix().encode("utf-8"),
    )


def _iter_cleaned_sentences(
    paths: Iterable[Path],
    root: Path,
    tokenizer: Tokenizer,
) -> Iterator[tuple[list[str], CleanResult]]:
    """Yield every cleaned line and attach source locations to errors."""

    root = Path(root)
    for path in paths:
        path = Path(path)
        try:
            with path.open("r", encoding="utf-8", errors="strict") as corpus:
                for line_number, line in enumerate(corpus, start=1):
                    try:
                        cleaned = clean_line(line, strip_bom=line_number == 1)
                    except ValueError as error:
                        raise ValueError(f"{path}:{line_number}: {error}") from error
                    words = tokenizer.tokenize(cleaned.text)
                    yield words, cleaned
        except UnicodeDecodeError as error:
            try:
                display_path = path.relative_to(root)
            except ValueError:
                display_path = path
            raise ValueError(f"{display_path}: malformed UTF-8: {error}") from error


def iter_sentences(
    paths: Iterable[Path],
    root: Path,
    tokenizer: Tokenizer,
) -> Iterator[list[str]]:
    """Yield cleaned, non-empty sentences."""

    for words, _cleaned in _iter_cleaned_sentences(paths, root, tokenizer):
        if words:
            yield words


def count_corpus(
    paths: Iterable[Path],
    root: Path,
    tokenizer: Tokenizer,
    *,
    order: int = 3,
    selected_vocabulary: AbstractSet[str] | None = None,
    max_count_entries: int = 1_000_000,
    max_model_entries: int = 5_000_000,
    work_dir: Path | None = None,
) -> CountSet:
    """Count sparse N-grams without creating links across sentence/OOV boundaries."""

    if order not in (1, 2, 3):
        raise ValueError("order must be 1, 2, or 3")
    if max_count_entries < 1 or max_model_entries < 1:
        raise ValueError("count entry limits must be positive")

    unigram_counter = _SpillCounter("unigram", max_count_entries, max_model_entries, work_dir)
    bigram_counter = _SpillCounter("bigram", max_count_entries, max_model_entries, work_dir)
    trigram_counter = _SpillCounter("trigram", max_count_entries, max_model_entries, work_dir)
    counters = (unigram_counter, bigram_counter, trigram_counter)
    sentence_count = 0
    token_count = 0
    changed_line_count = 0
    discarded_token_count = 0
    empty_line_count = 0

    try:
        for words, cleaned in _iter_cleaned_sentences(paths, root, tokenizer):
            changed_line_count += int(cleaned.changed)
            discarded_token_count += cleaned.discarded_tokens
            if not words:
                empty_line_count += 1
                continue
            sentence_count += 1
            window: deque[str] = deque(maxlen=2)
            for word in words:
                if selected_vocabulary is not None and word not in selected_vocabulary:
                    window.clear()
                    continue
                unigram_counter.add((word,))
                token_count += 1
                if order >= 2 and window:
                    bigram_counter.add((window[-1], word))
                if order >= 3 and len(window) >= 2:
                    trigram_counter.add((window[-2], window[-1], word))
                window.append(word)

        unigram_tuples = unigram_counter.finish()
        bigrams = bigram_counter.finish() if order >= 2 else {}
        trigrams = trigram_counter.finish() if order >= 3 else {}
        unigrams = {key[0]: count for key, count in unigram_tuples.items()}
        return CountSet(
            unigram=unigrams,
            bigram=bigrams,
            trigram=trigrams,
            sentence_count=sentence_count,
            token_count=token_count,
            changed_line_count=changed_line_count,
            discarded_token_count=discarded_token_count,
            empty_line_count=empty_line_count,
            spill_run_count=sum(counter.spill_run_count for counter in counters),
        )
    finally:
        for counter in counters:
            counter.cleanup()

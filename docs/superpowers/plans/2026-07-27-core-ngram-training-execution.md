# NianIME `core.ngram` Production Training Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Produce and verify a reproducible Chinese-prose `core.ngram` candidate using the existing NianIME `.ngram v1` compiler and C++ runtime.

**Architecture:** A streaming preparation layer reads one pinned Chinese Wikipedia XML dump, removes non-prose markup, creates deterministic word-tokenized training and holdout files, and records provenance. The existing builder compiles sparse probabilities unchanged. Python measures holdout coverage; an optional C++ diagnostic loads the exact model with `NgramModel` and evaluates the existing `CandidateRanker`.

**Tech Stack:** Python 3.14; `jieba==0.42.1`; `mwparserfromhell==0.6.6`; C++17; CMake 3.25; current NianIME language-model runtime.

## Global Constraints

- Do not change `src/input`, `src/engine`, Dictionary, Decoder, CandidateGenerator, `.ndict`, or `.ngram v1` layout.
- Use a dated dump URL with upstream checksum, local SHA256, license, and attribution recorded before publication.
- Keep raw dump, extracted prose, tokenized corpus, spill files, and candidate binary outside ordinary Git history.
- Feed the builder strict UTF-8 whitespace-tokenized sentences; do not use its `simple` tokenizer for production.
- Keep sparse MLE log probabilities and current trigram-to-bigram-to-unigram-to-floor fallback.
- Fail on record limits and checksum errors; tune frequency thresholds instead of increasing safeguards.
- Accept a release candidate only at or below 128 MiB, with byte-reproducible output and passing Python/C++ validation.

---

## File Map

- `tools/ngram_builder/training_requirements.txt`: pinned preprocessing dependencies.
- `tools/ngram_builder/wiki_corpus.py`: streaming XML, markup cleanup, sentence splitting, stable holdout selection.
- `tools/ngram_builder/segmenter.py`: deterministic Jieba adapter and Nian `.dict` reader.
- `tools/ngram_builder/prepare_wiki_corpus.py`: checksum validation, deduplication, atomic corpus/report output.
- `tools/ngram_builder/evaluate_model.py`: `.ngram v1` scorer and holdout metrics.
- `tools/ngram_builder/tests/test_wiki_corpus.py`: extraction tests.
- `tools/ngram_builder/tests/test_segmenter.py`: segmentation tests.
- `tools/ngram_builder/tests/test_prepare_wiki_corpus.py`: preparation integration tests.
- `tools/ngram_builder/tests/test_evaluate_model.py`: scoring and coverage tests.
- `tools/ngram_runtime_eval/`: optional exact-runtime loader and Ranker evaluator.
- `tools/ngram_builder/corpus/source_manifest.md`: immutable provenance and attribution.

## Task 1: Streaming Wikipedia extraction

**Files:** Create `training_requirements.txt`, `wiki_corpus.py`, and `test_wiki_corpus.py`.

**Interfaces:**

```python
@dataclass(frozen=True)
class WikiPage:
    page_id: str
    title: str
    text: str

def iter_main_pages(path: Path) -> Iterator[WikiPage]:
    """Yield non-redirect namespace-zero pages in dump order."""

def plain_prose(wikitext: str) -> str:
    """Return normalized visible prose without references or URLs."""

def split_sentences(text: str) -> list[str]:
    """Return NFKC sentences without terminal punctuation."""

def holdout_partition(page_id: str) -> bool:
    value = int.from_bytes(hashlib.sha256(page_id.encode("utf-8")).digest()[:8], "big")
    return value % 20 == 0
```

- [ ] Write failing tests asserting markup/ref/URL removal, NFKC sentence splitting, namespace/redirect filtering, and a deterministic approximately 5% holdout partition.
- [ ] Run `python -m pytest tools/ngram_builder/tests/test_wiki_corpus.py -q`; expect import failure.
- [ ] Add exactly `jieba==0.42.1` and `mwparserfromhell==0.6.6` to `training_requirements.txt`.
- [ ] Implement `iter_main_pages` with `bz2.open`, `ElementTree.iterparse`, revision text selection, and `element.clear()` after every page.
- [ ] Implement `plain_prose` with explicit ref/URL removal followed by `mwparserfromhell.parse(text).strip_code(normalize=True, collapse=True)`.
- [ ] Implement `split_sentences` using NFKC, whitespace collapse, `。！？!?` and line boundaries; reject controls and strings shorter than two visible characters.
- [ ] Run `python -m pytest tools/ngram_builder/tests/test_wiki_corpus.py tools/ngram_builder/tests/test_cleaner.py -q`; expect all pass.
- [ ] Commit: `git commit -m "feat: add streaming wiki corpus extraction"`.

## Task 2: Deterministic offline segmentation

**Files:** Create `segmenter.py` and `test_segmenter.py`.

**Interfaces:**

```python
@dataclass(frozen=True)
class SegmenterConfig:
    dictionary_paths: tuple[Path, ...]
    maximum_user_words: int = 500_000

def load_nian_words(paths: Sequence[Path], maximum: int) -> list[tuple[str, int]]:
    """Return words sorted by descending frequency then UTF-8 bytes."""

class NianJiebaSegmenter:
    def __init__(self, config: SegmenterConfig) -> None:
        self._tokenizer = jieba.Tokenizer()
        self._tokenizer.initialize()
        for word, frequency in load_nian_words(config.dictionary_paths, config.maximum_user_words):
            self._tokenizer.add_word(word, freq=frequency)

    def tokenize(self, text: str) -> list[str]:
        return [token for token in self._tokenizer.cut(text, HMM=False) if _valid_token(token)]
```

- [ ] Write failing tests for `.dict` parsing, duplicate-frequency merging, cap ordering, repeatability, and preservation of `NianIME`, `C++`, and `2026`.
- [ ] Run `python -m pytest tools/ngram_builder/tests/test_segmenter.py -q`; expect import failure.
- [ ] Parse each row as word, one or more pinyin fields, final integer frequency; reject malformed and >128-code-point words.
- [ ] Reject empty, control-containing, whitespace-only, and punctuation-only produced tokens; never mutate global Jieba state and never enable HMM.
- [ ] Run the test twice in one process; expect identical results and all pass.
- [ ] Commit: `git commit -m "feat: add deterministic training segmenter"`.

## Task 3: Source-verified train/holdout corpus CLI

**Files:** Create `prepare_wiki_corpus.py` and `test_prepare_wiki_corpus.py`.

**Interfaces:**

```python
@dataclass(frozen=True)
class PrepareConfig:
    input_path: Path
    output_dir: Path
    source_sha256: str
    dictionary_paths: tuple[Path, ...] = ()
    maximum_user_words: int = 500_000
    maximum_pages: int = 0

@dataclass(frozen=True)
class PrepareResult:
    train_path: Path
    holdout_path: Path
    report_path: Path
    report: dict[str, Any]

def prepare(config: PrepareConfig) -> PrepareResult:
    """Validate source, prepare both partitions, and publish atomically."""
```

- [ ] Write failing tests for source-SHA mismatch, duplicate sentences, partition output, strict UTF-8, report hashes, and rollback on simulated publication failure.
- [ ] Run `python -m pytest tools/ngram_builder/tests/test_prepare_wiki_corpus.py -q`; expect import failure.
- [ ] Validate the 64-hex source SHA256 before creating output.
- [ ] Deduplicate normalized sentence SHA256 values in temporary SQLite table `seen(digest BLOB PRIMARY KEY)`.
- [ ] Emit only whitespace-joined tokens plus newline; assign partitions by originating page ID.
- [ ] Stage `train.txt`, `holdout.txt`, and `prepare.report.json` in a temporary sibling directory, flush/fsync, validate strict UTF-8, then atomically replace the destination.
- [ ] Report source/dictionary/output SHA256 values, dependency versions, page/sentence/token/rejection/duplicate counts, and elapsed seconds.
- [ ] Expose `--input`, `--output-dir`, `--source-sha256`, repeated `--dictionary`, `--max-user-words`, and `--max-pages`.
- [ ] Run focused tests and compile the test train file with existing `build_ngram.py`; expect model and report output.
- [ ] Commit: `git commit -m "feat: prepare reproducible wiki training corpus"`.

## Task 4: Python holdout evaluator

**Files:** Create `evaluate_model.py` and `test_evaluate_model.py`.

**Interfaces:**

```python
class NgramScorer:
    FLOOR_LOG_PROBABILITY = -20.0

    @classmethod
    def from_path(cls, path: Path) -> "NgramScorer":
        data = path.read_bytes()
        metadata = validate_ngram(data)
        return cls(data, metadata)

    def score(self, words: Sequence[str]) -> float:
        """Return the runtime-compatible average score for all tokens."""

def evaluate(model_path: Path, corpus_path: Path) -> dict[str, object]:
    """Return coverage, score, count, checksum, and timing metrics."""
```

- [ ] Write failing tests using `golden.ngram` for known trigram preference, bigram/unigram/floor fallback, OOV count, query/hit counts, and deterministic JSON.
- [ ] Run `python -m pytest tools/ngram_builder/tests/test_evaluate_model.py -q`; expect import failure.
- [ ] Call `validate_ngram` before unpacking existing `UNIGRAM_STRUCT`, `BIGRAM_STRUCT`, and `TRIGRAM_STRUCT` records.
- [ ] Match `NgramModel::score`: OOV ID equals vocabulary count; for every position try valid trigram, bigram, unigram, then `-20.0`; average across the complete sequence.
- [ ] Report token/OOV counts, unigram/bigram/trigram query and hit counts, average score, model/corpus SHA256, model counts, and elapsed seconds.
- [ ] Write `--output` JSON through temporary file plus atomic replacement.
- [ ] Run evaluator and format tests; expect all pass and the golden score within `0.0001` of C++ expectation.
- [ ] Commit: `git commit -m "feat: evaluate ngram holdout coverage"`.

## Task 5: Exact C++ runtime and Ranker evaluator

**Files:** Modify root `CMakeLists.txt`; create `tools/ngram_runtime_eval/CMakeLists.txt`, `main.cpp`, `ranking_cases.tsv`, and `README.md`.

**Target contract:**

```cmake
option(NIAN_BUILD_NGRAM_RUNTIME_EVAL "Build offline N-gram runtime evaluator" OFF)
if(NIAN_BUILD_NGRAM_RUNTIME_EVAL)
    add_subdirectory(tools/ngram_runtime_eval)
endif()
```

- [ ] Add a six-case TSV fixture with fields `case_id`, `context_words`, `candidate_word`, `candidate_words`, `frequency`, `path_score`, and `expected_best`.
- [ ] Configure with `-DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON`; initially expect missing-subdirectory failure.
- [ ] Create `nian_ngram_runtime_eval`, link `nian_core`, privately include `${PROJECT_SOURCE_DIR}/src`, and enable the existing warnings target.
- [ ] Implement `--model`, `--cases`, and `--output`; read bytes, call `NgramModel::Load`, and return nonzero on invalid model or fixture.
- [ ] Group TSV candidates by case; compare default Ranker with `language=0.0` and loaded-model Ranker with `language=0.4` using `LanguageContext`.
- [ ] Emit sorted JSON containing model counts, load status, score breakdown, baseline rank, language rank, expected-best rank, and elapsed milliseconds.
- [ ] Build with Ninja and run on `tools/ngram_builder/tests/fixtures/golden.ngram`; expect exit code zero and all fixture cases present.
- [ ] Commit: `git commit -m "feat: add ngram runtime evaluation tool"`.

## Task 6: Provenance, download, and bounded pilot

**Files:** Modify `source_manifest.md`, builder README, and `data/language/README.md`. Store all training data under `E:\NianCorpus`.

- [ ] Install dependencies with `python -m pip install --requirement tools/ngram_builder/training_requirements.txt`; verify exact versions.
- [ ] Download `https://dumps.wikimedia.org/zhwiki/20260706/zhwiki-20260706-pages-articles-multistream.xml.bz2` to `E:\NianCorpus` using resumable `curl.exe --continue-at -`.
- [ ] Obtain the matching checksum from the dated official dump index and compute local SHA256 with `Get-FileHash`.
- [ ] Record dated URL, checksums, byte size, license URL, attribution, dependencies, dictionary SHA256 values, inclusion/exclusion rules, and review date in `source_manifest.md`.
- [ ] Prepare a 50,000-page pilot using both generated `.dict` files and `--max-pages 50000`.
- [ ] Compile three probes, all with order 3 and max-model-entries 5,000,000:

```text
A: unigram 5, bigram 3, trigram 2, vocabulary 200000
B: unigram 5, bigram 4, trigram 3, vocabulary 200000
C: unigram 8, bigram 5, trigram 4, vocabulary 160000
```

- [ ] Run Python holdout evaluation and the C++ runtime tool for every successful probe.
- [ ] Select the loosest thresholds projected below 128 MiB with clean tokens, successful load, and best coverage; do not raise record caps.
- [ ] Update documentation with exact commands and commit: `git commit -m "docs: record core ngram pilot provenance"`.

## Task 7: Full training, reproduction, and release decision

**Files:** Produce ignored local `data/language/core.ngram` plus report/holdout/runtime JSON; modify manifest and sanitized evaluation docs.

- [ ] Prepare the complete corpus with the frozen source, dependency versions, dictionary hashes, and tokenizer settings.
- [ ] Compile `core.ngram` with pilot-selected thresholds and external spill directory `E:\NianCorpus\work`.
- [ ] Validate Header/offset/count/CRC/SHA256 and ensure file size at most 128 MiB.
- [ ] Run full holdout evaluation and C++ runtime/ranking evaluation; record top-1, MRR, improvements, regressions, coverage, OOV, average score, load time, and ranking latency.
- [ ] Rebuild to `E:\NianCorpus\repro\core.ngram`; require equal SHA256 before acceptance.
- [ ] Run `python -m pytest tools/ngram_builder/tests -q`.
- [ ] Run fresh CMake/Ninja build and `ctest --output-on-failure`; require all pass.
- [ ] Commit only manifest, commands, and sanitized reports with `git commit -m "docs: record validated core ngram candidate"`.
- [ ] Do not commit the model binary until an explicit Release-asset or Git LFS policy exists and source terms permit redistribution; otherwise retain the verified local candidate and document SHA256/reproduction commands.

## Self-Review

- Tasks 1–3 cover streaming extraction, normalization, deterministic partitioning, segmentation, deduplication, atomic output, provenance inputs, and strict pre-tokenized corpus production.
- Tasks 4–5 validate the unchanged Python binary format and exact C++ loader/model/Ranker semantics.
- Tasks 6–7 cover immutable licensing metadata, bounded pilot selection, full model size, quality/performance reports, byte reproducibility, regression tests, and publication boundaries.
- No task changes Runtime, Engine, Dictionary, Decoder, CandidateGenerator, `.ndict`, or `.ngram v1`.

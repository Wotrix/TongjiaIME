"""NianTokenizer: Dictionary-based Chinese tokenizer for NianIME LM training.

Replaces jieba with forward maximum matching against the NianIME production
dictionary.  Handles Chinese words, English words, technical terms, numbers,
and mixed CJK/Latin input without HMM guessing.
"""

from __future__ import annotations

import re
import unicodedata
from collections.abc import Iterable, Mapping, Set
from dataclasses import dataclass, field


# ---------------------------------------------------------------------------
# Unicode ranges
# ---------------------------------------------------------------------------

_HAN_RANGES = (
    (0x3400, 0x4DBF),   # CJK Extension A
    (0x4E00, 0x9FFF),   # CJK Unified Ideographs
    (0xF900, 0xFAFF),   # CJK Compatibility Ideographs
    (0x20000, 0x2A6DF), # CJK Extension B
    (0x2A700, 0x2B73F), # CJK Extension C
    (0x2B740, 0x2B81F), # CJK Extension D
    (0x2B820, 0x2CEAF), # CJK Extension E
    (0x2CEB0, 0x2EBEF), # CJK Extension F
    (0x30000, 0x3134F), # CJK Extension G
    (0x31350, 0x323AF), # CJK Extension H
)


def _is_han(ch: str) -> bool:
    cp = ord(ch)
    return any(lo <= cp <= hi for lo, hi in _HAN_RANGES)


def _is_latin(ch: str) -> bool:
    cat = unicodedata.category(ch)
    return ch.isalpha() and not _is_han(ch) and cat in ("Ll", "Lu", "Lt", "Lm", "Lo")


# Characters allowed inside English/technical tokens
_ENG_EXTRA = set("+-_.#'/")


def _is_eng_char(ch: str) -> bool:
    if _is_han(ch):
        return False
    if ch.isalpha() or ch.isdigit():
        return True
    if ch in _ENG_EXTRA:
        return True
    cat = unicodedata.category(ch)
    return cat in ("Mn", "Mc")  # combining marks


# ---------------------------------------------------------------------------
# Tokenizer
# ---------------------------------------------------------------------------

@dataclass
class TokenizerStats:
    total_tokens: int = 0
    oov_tokens: int = 0
    matched_tokens: int = 0
    sentence_count: int = 0


class NianTokenizer:
    """Forward-maximum-matching tokenizer backed by the NianIME dictionary.

    Strategy
    --------
    1. Walk the input left to right.
    2. At each position, try to match the longest dictionary word starting there.
       - For Han characters: greedy longest match (max 8 chars).
       - For Latin/digit runs: consume the whole alphanumeric run as one token
         (case preserved), e.g. ``Python``, ``GPT-5``, ``C++``, ``iPhone16``.
    3. Unmatched Han characters become single-char tokens.
    4. Whitespace and punctuation are separators (not emitted).
    """

    def __init__(
        self,
        vocabulary: Set[str],
        max_word_len: int = 8,
    ) -> None:
        self._vocab: Set[str] = set(vocabulary)
        self._max_word_len = max_word_len

        # Build per-length lookup for Han maximum matching.
        # _han_lengths[char_count] = set of words with that many characters
        self._han_lengths: list[set[str]] = []
        for word in vocabulary:
            if not word:
                continue
            if _is_han(word[0]):
                wlen = len(word)
                while len(self._han_lengths) <= wlen:
                    self._han_lengths.append(set())
                self._han_lengths[wlen].add(word)

        # Single-char fallback set (every Han char in vocab as single-char token)
        self._single_chars: set[str] = {
            w for w in vocabulary if len(w) == 1 and _is_han(w)
        }

        # Stats
        self.stats = TokenizerStats()

    # ------------------------------------------------------------------
    # Public API
    # ------------------------------------------------------------------

    def tokenize(self, text: str) -> list[str]:
        """Tokenize *text* into a list of word tokens."""
        self.stats.sentence_count += 1
        if not text:
            return []

        # NFKC normalize
        text = unicodedata.normalize("NFKC", text)

        tokens: list[str] = []
        i = 0
        n = len(text)

        while i < n:
            ch = text[i]

            # Skip whitespace
            if ch.isspace():
                i += 1
                continue

            # Skip punctuation / symbols (they act as separators)
            if self._is_separator(ch):
                i += 1
                continue

            # Latin / alphanumeric run
            if _is_latin(ch) or ch.isdigit():
                token, next_i = self._consume_latin(text, i)
                if token:
                    tokens.append(token)
                    self.stats.total_tokens += 1
                    if token in self._vocab:
                        self.stats.matched_tokens += 1
                    else:
                        self.stats.oov_tokens += 1
                i = next_i
                continue

            # Han character(s): forward maximum matching
            if _is_han(ch):
                token, next_i = self._match_han(text, i)
                if token:
                    tokens.append(token)
                    self.stats.total_tokens += 1
                    if token in self._vocab:
                        self.stats.matched_tokens += 1
                    else:
                        self.stats.oov_tokens += 1
                i = next_i
                continue

            # Other characters (rare): skip
            i += 1

        return tokens

    # ------------------------------------------------------------------
    # Internal helpers
    # ------------------------------------------------------------------

    @staticmethod
    def _is_separator(ch: str) -> bool:
        if ch.isspace():
            return True
        cat = unicodedata.category(ch)
        # Punctuation (P*) and Symbols (S*) are separators
        return cat.startswith("P") or cat.startswith("S")

    # Characters that may appear at token boundaries but should be stripped
    # if they end up at the very start/end of a token.  We only strip a single
    # trailing period or comma (common sentence-final punctuation that got
    # swept into the token), NOT technical characters like '+'.
    _TRAILING_STRIP = frozenset({".", ","})
    _LEADING_STRIP = frozenset({"-", "#", "'"})

    def _consume_latin(self, text: str, start: int) -> tuple[str, int]:
        """Consume a Latin/alphanumeric/technical token.

        Greedily consumes letters, digits, and a small set of punctuation
        (``+ - _ . # ' /``) that commonly appear inside technical identifiers.
        Only a single trailing period is stripped (sentence punctuation),
        so ``C++`` and ``GPT-5`` are preserved intact.
        """
        i = start
        n = len(text)
        while i < n and _is_eng_char(text[i]):
            i += 1
        token = text[start:i]
        # Strip at most one trailing period (likely sentence punctuation)
        if len(token) > 1 and token[-1] in self._TRAILING_STRIP:
            token = token[:-1]
            i -= 1
        # Strip leading chars that are unlikely to start a token
        if len(token) > 1 and token[0] in self._LEADING_STRIP:
            # Keep leading '.' for things like .NET
            if token[0] != '.' and not token[1].isdigit():
                token = token[1:]
                start += 1
        return token, i

    def _match_han(self, text: str, start: int) -> tuple[str, int]:
        """Forward maximum matching for Han characters.

        Tries the longest possible dictionary word starting at *start*,
        falling back to shorter matches, and finally to a single character.
        """
        n = len(text)
        max_len = min(self._max_word_len, n - start)

        # Try longest match first
        for length in range(max_len, 1, -1):
            candidate = text[start : start + length]
            # All chars must be Han
            if not all(_is_han(c) for c in candidate):
                continue
            if length < len(self._han_lengths) and candidate in self._han_lengths[length]:
                return candidate, start + length

        # Fallback: single Han character
        return text[start], start + 1


def load_dictionary_vocabulary(
    dict_paths: Iterable[str],
    ndict_paths: Iterable[str] | None = None,
    skip_names: set[str] | None = None,
) -> dict[str, int]:
    """Load vocabulary from .dict text files and .ndict binary files.

    Parameters
    ----------
    dict_paths
        Paths to ``.dict`` text files (format: ``word pinyin1 pinyin2 ... freq``).
    ndict_paths
        Paths to ``.ndict`` binary files (parsed with build_ndict.read_ndict).
    skip_names
        Filenames to skip (e.g. ``{"kaomoji.ndict"}``).

    Returns
    -------
    dict mapping word -> frequency (highest frequency wins on duplicates).
    """
    if skip_names is None:
        skip_names = set()

    vocab: dict[str, int] = {}

    # --- Text .dict files ---
    for path in dict_paths:
        from pathlib import Path
        p = Path(path)
        if not p.exists():
            continue
        with p.open("r", encoding="utf-8", errors="replace") as f:
            for line in f:
                tokens = line.strip().split()
                if not tokens or tokens[0].startswith("#"):
                    continue
                if len(tokens) < 3:
                    continue
                word = tokens[0]
                try:
                    freq = int(tokens[-1])
                except ValueError:
                    continue
                if not word or freq <= 0:
                    continue
                if word in vocab:
                    vocab[word] = max(vocab[word], freq)
                else:
                    vocab[word] = freq

    # --- Binary .ndict files ---
    if ndict_paths:
        import sys
        import importlib.util
        from pathlib import Path

        # Load build_ndict module
        ndict_builder_path = Path(__file__).parent.parent / "ndict_builder" / "build_ndict.py"
        if ndict_builder_path.exists():
            spec = importlib.util.spec_from_file_location("build_ndict", ndict_builder_path)
            if spec and spec.loader:
                build_ndict = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(build_ndict)

                for path in ndict_paths:
                    p = Path(path)
                    if not p.exists():
                        continue
                    if p.name in skip_names:
                        continue
                    try:
                        parsed = build_ndict.read_ndict(p)
                        entry_count = parsed["entry_count"]
                        # Iterate all keys to extract words
                        # The lookup function requires a key (pinyin), but we can
                        # access the raw data differently. Let's parse manually.
                        _extract_ndict_words(p, vocab)
                    except Exception:
                        # Fallback: try manual extraction
                        _extract_ndict_words(p, vocab)

    return vocab


def _extract_ndict_words(path, vocab: dict[str, int]) -> None:
    """Extract words from a .ndict file by reading the Entry and WordBlob sections."""
    import struct
    from pathlib import Path

    MAGIC = b"NIANDCT\0"
    HEADER = struct.Struct("<8sIIIIQQIIQQ32sII")
    SECTION = struct.Struct("<IIQQQII")
    ENTRY = struct.Struct("<QIIII")

    SECTION_ENTRY = 4
    SECTION_WORD_BLOB = 5

    data = Path(path).read_bytes()
    if len(data) < HEADER.size:
        return
    header = HEADER.unpack_from(data)
    if header[0] != MAGIC:
        return

    section_count = header[7]
    section_dir_offset = header[9]

    entry_section = None
    word_section = None

    for i in range(section_count):
        sec = SECTION.unpack_from(data, section_dir_offset + i * SECTION.size)
        sec_type = sec[0]
        if sec_type == SECTION_ENTRY:
            entry_section = sec
        elif sec_type == SECTION_WORD_BLOB:
            word_section = sec

    if entry_section is None or word_section is None:
        return

    entry_offset = entry_section[2]
    entry_count = entry_section[4]
    word_blob_offset = word_section[2]

    for i in range(entry_count):
        record_offset = entry_offset + i * ENTRY.size
        word_offset, word_length, frequency, _, _ = ENTRY.unpack_from(data, record_offset)
        word = data[word_blob_offset + word_offset : word_blob_offset + word_offset + word_length].decode("utf-8", errors="replace")
        if word and frequency > 0:
            if word in vocab:
                vocab[word] = max(vocab[word], frequency)
            else:
                vocab[word] = frequency

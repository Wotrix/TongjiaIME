"""Deterministic normalization for sentence-corpus input."""

from dataclasses import dataclass
import unicodedata


_EDGE_PUNCTUATION = frozenset(
    "，。！？；：、,.!?;:\"'“”‘’（）()【】[]《》〈〉<>〔〕{}…—"
)


@dataclass(frozen=True)
class CleanResult:
    text: str
    changed: bool
    discarded_tokens: int


def _reject_controls(text: str) -> None:
    for character in text:
        if unicodedata.category(character) == "Cc" and not character.isspace():
            raise ValueError(f"control character U+{ord(character):04X} is not allowed")


def _strip_edge_punctuation(token: str) -> str:
    start = 0
    end = len(token)
    while start < end and token[start] in _EDGE_PUNCTUATION:
        start += 1
    while end > start and token[end - 1] in _EDGE_PUNCTUATION:
        end -= 1
    return token[start:end]


def _only_punctuation_or_symbols(token: str) -> bool:
    return bool(token) and all(unicodedata.category(char)[0] in {"P", "S"} for char in token)


def clean_line(text: str, *, strip_bom: bool = True) -> CleanResult:
    """Normalize one corpus line without inferring Chinese word boundaries."""

    original = text
    if strip_bom and text.startswith("\ufeff"):
        text = text[1:]
    _reject_controls(text)
    normalized = unicodedata.normalize("NFKC", text)

    tokens: list[str] = []
    discarded = 0
    for token in normalized.split():
        cleaned = _strip_edge_punctuation(token)
        if cleaned and not _only_punctuation_or_symbols(cleaned):
            tokens.append(cleaned)
        else:
            discarded += 1

    result = " ".join(tokens)
    return CleanResult(
        text=result,
        changed=result != original.rstrip("\r\n"),
        discarded_tokens=discarded,
    )

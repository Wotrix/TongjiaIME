"""Replaceable tokenizers for normalized N-gram corpus lines."""

from typing import Protocol
import unicodedata


class Tokenizer(Protocol):
    def tokenize(self, text: str) -> list[str]:
        """Return tokens for one normalized sentence."""


class PretokenizedTokenizer:
    """Respect whitespace supplied by the corpus as the only word boundary."""

    def tokenize(self, text: str) -> list[str]:
        return text.split()


def _is_han(character: str) -> bool:
    codepoint = ord(character)
    return (
        0x3400 <= codepoint <= 0x4DBF
        or 0x4E00 <= codepoint <= 0x9FFF
        or 0xF900 <= codepoint <= 0xFAFF
        or 0x20000 <= codepoint <= 0x323AF
    )


def _kind(character: str) -> str | None:
    if _is_han(character):
        return "han"
    if character.isdecimal():
        return "digit"
    if character.isalpha() and not _is_han(character):
        return "latin"
    if character in "+#-._" or unicodedata.category(character).startswith("M"):
        return "latin"
    return None


class SimpleChineseTokenizer:
    """Conservative fallback that splits Han, Latin-like, and digit runs."""

    def tokenize(self, text: str) -> list[str]:
        tokens: list[str] = []
        current: list[str] = []
        current_kind: str | None = None

        def flush() -> None:
            nonlocal current, current_kind
            if current:
                tokens.append("".join(current))
                current = []
            current_kind = None

        for character in text:
            if character.isspace():
                flush()
                continue
            kind = _kind(character)
            if kind is None:
                flush()
                continue
            if current_kind is not None and kind != current_kind:
                flush()
            current.append(character)
            current_kind = kind
        flush()
        return tokens

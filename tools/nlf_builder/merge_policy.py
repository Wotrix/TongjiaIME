"""Deterministic frequency merge policy for normalized dictionary sources."""

from __future__ import annotations

from collections import defaultdict
from typing import Iterable

from sources import SourceEntry


_UINT32_MAX = 4_294_967_295
_NLF_TAG_SPECIFICITY = {
    "common": 0,
    "place": 1,
    "history": 2,
    "idiom": 3,
    "tech": 4,
}


def _same_source_choice_key(entry: SourceEntry) -> tuple[int, int, str]:
    tag = entry.tag or ""
    return (
        entry.frequency,
        _NLF_TAG_SPECIFICITY.get(tag, -1),
        tag,
    )


def _merged_tag(entries: list[SourceEntry]) -> str | None:
    tags = {entry.tag for entry in entries if entry.tag}
    if not tags:
        return None
    return max(tags, key=lambda tag: (_NLF_TAG_SPECIFICITY.get(tag, -1), tag))


def merge_source_entries(entries: Iterable[SourceEntry]) -> list[SourceEntry]:
    """Keep same-source maxima, then sum the retained rows across sources."""

    same_source: dict[tuple[str, str], SourceEntry] = {}
    for entry in entries:
        key = (entry.source, entry.word)
        current = same_source.get(key)
        if current is None or _same_source_choice_key(entry) > _same_source_choice_key(
            current
        ):
            same_source[key] = entry

    by_word: dict[str, list[SourceEntry]] = defaultdict(list)
    for entry in same_source.values():
        by_word[entry.word].append(entry)

    merged: list[SourceEntry] = []
    for word in sorted(by_word):
        word_entries = by_word[word]
        frequency = sum(entry.frequency for entry in word_entries)
        if frequency > _UINT32_MAX:
            raise ValueError(f"combined frequency exceeds uint32 for word: {word}")
        sources = "+".join(sorted(entry.source for entry in word_entries))
        merged.append(
            SourceEntry(word, frequency, sources, _merged_tag(word_entries))
        )

    return merged

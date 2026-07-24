"""Shared data model for offline dictionary source adapters."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True, slots=True)
class SourceEntry:
    """One normalized word-frequency row read from an external source."""

    word: str
    frequency: int
    source: str
    tag: str | None = None

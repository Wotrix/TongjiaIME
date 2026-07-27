"""Streaming extraction helpers for Chinese Wikipedia training corpora."""

from __future__ import annotations

import bz2
import hashlib
import re
import unicodedata
from dataclasses import dataclass
from pathlib import Path
from typing import Iterator
from xml.etree import ElementTree

import mwparserfromhell


_REF_RE = re.compile(r"<ref\b[^>]*>.*?</ref\s*>|<ref\b[^>]*/\s*>", re.IGNORECASE | re.DOTALL)
_URL_RE = re.compile(r"https?://[A-Za-z0-9._~:/?#\[\]@!$&()*+,;=%-]+", re.IGNORECASE)
_WHITESPACE_RE = re.compile(r"\s+")
_SENTENCE_BOUNDARY_RE = re.compile(r"[。！？!?\r\n]+")


@dataclass(frozen=True)
class WikiPage:
    page_id: str
    title: str
    text: str


def holdout_partition(page_id: str) -> bool:
    """Return whether a page belongs to the stable five-percent holdout."""

    digest = hashlib.sha256(page_id.encode("utf-8")).digest()
    value = int.from_bytes(digest[:8], "big")
    return value % 20 == 0


def plain_prose(wikitext: str) -> str:
    """Return visible prose with references, URLs, and wiki markup removed."""

    without_references = _REF_RE.sub(" ", wikitext)
    without_urls = _URL_RE.sub(" ", without_references)
    parsed = mwparserfromhell.parse(without_urls)
    prose = parsed.strip_code(normalize=True, collapse=True)
    return _WHITESPACE_RE.sub(" ", prose).strip()


def split_sentences(text: str) -> list[str]:
    """Split normalized prose into useful sentences without terminal punctuation."""

    normalized = unicodedata.normalize("NFKC", text)
    sentences: list[str] = []
    for fragment in _SENTENCE_BOUNDARY_RE.split(normalized):
        if any(
            unicodedata.category(character).startswith("C")
            and not character.isspace()
            for character in fragment
        ):
            continue
        sentence = _WHITESPACE_RE.sub(" ", fragment).strip()
        visible_count = sum(
            1
            for character in sentence
            if not character.isspace()
            and not unicodedata.category(character).startswith("C")
        )
        if visible_count >= 2:
            sentences.append(sentence)
    return sentences


def _local_name(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]


def _revision_text(revision: ElementTree.Element) -> str | None:
    for element in revision.iter():
        if _local_name(element.tag) == "text":
            return element.text or ""
    return None


def iter_main_pages(path: Path) -> Iterator[WikiPage]:
    """Yield non-redirect namespace-zero pages in dump order."""

    with bz2.open(path, "rb") as stream:
        for _event, element in ElementTree.iterparse(stream, events=("end",)):
            if _local_name(element.tag) != "page":
                continue

            page_id = ""
            title = ""
            namespace = ""
            text: str | None = None
            redirect = False

            for child in element:
                name = _local_name(child.tag)
                if name == "title":
                    title = child.text or ""
                elif name == "ns":
                    namespace = child.text or ""
                elif name == "id":
                    page_id = child.text or ""
                elif name == "redirect":
                    redirect = True
                elif name == "revision":
                    revision_text = _revision_text(child)
                    if revision_text is not None:
                        text = revision_text

            page = None
            if namespace == "0" and not redirect and page_id and text and text.strip():
                page = WikiPage(page_id=page_id, title=title, text=text)

            element.clear()
            if page is not None:
                yield page

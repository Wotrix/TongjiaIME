"""Compiler and strict validator for the existing NianIME .ngram v1 layout."""

from dataclasses import dataclass
import math
from pathlib import Path
import struct
import zlib

from .probability import ProbabilityTables, utf8_key


MAGIC = b"NIANGRM\0"
VERSION = 1
BYTE_ORDER = 0x01020304
HEADER_STRUCT = struct.Struct("<8sIIIIQQQQQQQQQQII")
VOCABULARY_STRUCT = struct.Struct("<QII")
UNIGRAM_STRUCT = struct.Struct("<If")
BIGRAM_STRUCT = struct.Struct("<IIf")
TRIGRAM_STRUCT = struct.Struct("<IIIf")


@dataclass(frozen=True)
class NgramMetadata:
    magic: bytes
    version: int
    header_size: int
    byte_order: int
    order: int
    vocabulary_count: int
    unigram_count: int
    bigram_count: int
    trigram_count: int
    vocabulary_offset: int
    vocabulary_blob_offset: int
    unigram_offset: int
    bigram_offset: int
    trigram_offset: int
    file_size: int
    content_crc32: int
    reserved: int
    words: tuple[str, ...]

    @property
    def section_offsets(self) -> tuple[int, ...]:
        return (
            self.vocabulary_offset,
            self.vocabulary_blob_offset,
            self.unigram_offset,
            self.bigram_offset,
            self.trigram_offset,
        )


def _align(buffer: bytearray) -> None:
    buffer.extend(b"\0" * ((-len(buffer)) % 8))


def _valid_probability(value: float) -> bool:
    return math.isfinite(value) and value <= 0.0


def _require_probability(value: float) -> None:
    if not _valid_probability(value):
        raise ValueError("probability must be finite and non-positive")


def compile_ngram(
    vocabulary: tuple[str, ...] | list[str],
    tables: ProbabilityTables,
    order: int = 3,
) -> bytes:
    """Compile already-counted probabilities into the runtime's packed layout."""

    if order not in (1, 2, 3):
        raise ValueError("order must be 1, 2, or 3")
    words = tuple(sorted(vocabulary, key=utf8_key))
    if not words:
        raise ValueError("vocabulary cannot be empty")
    if len(set(words)) != len(words):
        raise ValueError("vocabulary contains duplicate words")
    if set(tables.unigram) != set(words):
        raise ValueError("vocabulary and unigram table must contain the same words")
    if len(words) > 0xFFFFFFFF:
        raise ValueError("vocabulary exceeds uint32 word IDs")

    word_ids = {word: index for index, word in enumerate(words)}
    data = bytearray(HEADER_STRUCT.size)
    _align(data)
    vocabulary_offset = len(data)
    data.extend(b"\0" * (len(words) * VOCABULARY_STRUCT.size))
    _align(data)
    vocabulary_blob_offset = len(data)

    vocabulary_records: list[tuple[int, int, int]] = []
    for word in words:
        encoded = word.encode("utf-8")
        if not encoded or len(encoded) > 0xFFFFFFFF:
            raise ValueError("vocabulary words must have 1..UINT32_MAX UTF-8 bytes")
        vocabulary_records.append((len(data) - vocabulary_blob_offset, len(encoded), 0))
        data.extend(encoded)
    for index, record in enumerate(vocabulary_records):
        VOCABULARY_STRUCT.pack_into(
            data,
            vocabulary_offset + index * VOCABULARY_STRUCT.size,
            *record,
        )

    _align(data)
    unigram_offset = len(data)
    for word in words:
        probability = tables.unigram[word]
        _require_probability(probability)
        data.extend(UNIGRAM_STRUCT.pack(word_ids[word], probability))

    _align(data)
    bigram_offset = len(data)
    bigram_records: list[tuple[int, int, float]] = []
    if order >= 2:
        for (previous, word), probability in tables.bigram.items():
            if previous not in word_ids or word not in word_ids:
                raise ValueError("bigram references a word outside the vocabulary")
            _require_probability(probability)
            bigram_records.append((word_ids[previous], word_ids[word], probability))
        bigram_records.sort(key=lambda record: record[:2])
        for record in bigram_records:
            data.extend(BIGRAM_STRUCT.pack(*record))

    _align(data)
    trigram_offset = len(data)
    trigram_records: list[tuple[int, int, int, float]] = []
    if order >= 3:
        for (first, second, word), probability in tables.trigram.items():
            if first not in word_ids or second not in word_ids or word not in word_ids:
                raise ValueError("trigram references a word outside the vocabulary")
            _require_probability(probability)
            trigram_records.append(
                (word_ids[first], word_ids[second], word_ids[word], probability)
            )
        trigram_records.sort(key=lambda record: record[:3])
        for record in trigram_records:
            data.extend(TRIGRAM_STRUCT.pack(*record))

    content_crc32 = zlib.crc32(data[HEADER_STRUCT.size :]) & 0xFFFFFFFF
    HEADER_STRUCT.pack_into(
        data,
        0,
        MAGIC,
        VERSION,
        HEADER_STRUCT.size,
        BYTE_ORDER,
        order,
        len(words),
        len(words),
        len(bigram_records),
        len(trigram_records),
        vocabulary_offset,
        vocabulary_blob_offset,
        unigram_offset,
        bigram_offset,
        trigram_offset,
        len(data),
        content_crc32,
        0,
    )
    result = bytes(data)
    validate_ngram(result)
    return result


def _section_end(offset: int, count: int, record_size: int) -> int:
    if count < 0 or offset < 0:
        raise ValueError("negative section range")
    end = offset + count * record_size
    if end < offset:
        raise ValueError("section range overflow")
    return end


def validate_ngram(data: bytes) -> NgramMetadata:
    """Validate structural and semantic invariants used by NgramLoader."""

    if len(data) < HEADER_STRUCT.size:
        raise ValueError("file is smaller than the ngram header")
    fields = HEADER_STRUCT.unpack_from(data)
    metadata = NgramMetadata(*fields, words=())

    if metadata.magic != MAGIC:
        raise ValueError("invalid ngram magic")
    if metadata.version != VERSION:
        raise ValueError("unsupported ngram version")
    if metadata.header_size != HEADER_STRUCT.size:
        raise ValueError("invalid header size")
    if metadata.byte_order != BYTE_ORDER:
        raise ValueError("unsupported byte order")
    if metadata.order not in (1, 2, 3):
        raise ValueError("invalid ngram order")
    if metadata.order < 2 and metadata.bigram_count != 0:
        raise ValueError("order-1 model contains bigrams")
    if metadata.order < 3 and metadata.trigram_count != 0:
        raise ValueError("model order does not permit trigrams")
    if metadata.vocabulary_count != metadata.unigram_count:
        raise ValueError("vocabulary and unigram counts differ")
    if metadata.vocabulary_count > 0xFFFFFFFF:
        raise ValueError("vocabulary exceeds uint32 word IDs")
    if metadata.file_size != len(data):
        raise ValueError("header file size does not match data")

    offsets = metadata.section_offsets
    if any(offset % 8 != 0 for offset in offsets):
        raise ValueError("section offset is not 8-byte aligned")
    if metadata.vocabulary_offset < metadata.header_size:
        raise ValueError("vocabulary offset precedes the header")
    if list(offsets) != sorted(offsets):
        raise ValueError("section offsets are not monotonic")

    vocabulary_end = _section_end(
        metadata.vocabulary_offset,
        metadata.vocabulary_count,
        VOCABULARY_STRUCT.size,
    )
    unigram_end = _section_end(
        metadata.unigram_offset,
        metadata.unigram_count,
        UNIGRAM_STRUCT.size,
    )
    bigram_end = _section_end(
        metadata.bigram_offset,
        metadata.bigram_count,
        BIGRAM_STRUCT.size,
    )
    trigram_end = _section_end(
        metadata.trigram_offset,
        metadata.trigram_count,
        TRIGRAM_STRUCT.size,
    )
    if vocabulary_end > metadata.vocabulary_blob_offset:
        raise ValueError("vocabulary records overlap the vocabulary blob")
    if metadata.vocabulary_blob_offset > metadata.unigram_offset:
        raise ValueError("vocabulary blob offset is invalid")
    if unigram_end > metadata.bigram_offset:
        raise ValueError("unigram section overlaps bigrams")
    if bigram_end > metadata.trigram_offset:
        raise ValueError("bigram section overlaps trigrams")
    if trigram_end > len(data):
        raise ValueError("trigram section exceeds file bounds")
    if (zlib.crc32(data[metadata.header_size :]) & 0xFFFFFFFF) != metadata.content_crc32:
        raise ValueError("content CRC32 mismatch")

    blob_size = metadata.unigram_offset - metadata.vocabulary_blob_offset
    raw_words: list[bytes] = []
    words: list[str] = []
    for index in range(metadata.vocabulary_count):
        record_offset = metadata.vocabulary_offset + index * VOCABULARY_STRUCT.size
        word_offset, word_length, _reserved = VOCABULARY_STRUCT.unpack_from(data, record_offset)
        if word_length == 0 or word_offset + word_length > blob_size:
            raise ValueError("vocabulary word range is invalid")
        raw_word = data[
            metadata.vocabulary_blob_offset + word_offset :
            metadata.vocabulary_blob_offset + word_offset + word_length
        ]
        if raw_words and raw_words[-1] >= raw_word:
            raise ValueError("vocabulary is not in strict UTF-8 order")
        try:
            word = raw_word.decode("utf-8", errors="strict")
        except UnicodeDecodeError as error:
            raise ValueError("vocabulary contains malformed UTF-8") from error
        raw_words.append(raw_word)
        words.append(word)

    for index in range(metadata.unigram_count):
        word_id, probability = UNIGRAM_STRUCT.unpack_from(
            data, metadata.unigram_offset + index * UNIGRAM_STRUCT.size
        )
        if word_id != index:
            raise ValueError("unigram word IDs are not contiguous")
        if not _valid_probability(probability):
            raise ValueError("unigram probability is invalid")

    previous_bigram: tuple[int, int] | None = None
    for index in range(metadata.bigram_count):
        previous_id, word_id, probability = BIGRAM_STRUCT.unpack_from(
            data, metadata.bigram_offset + index * BIGRAM_STRUCT.size
        )
        if previous_id >= metadata.vocabulary_count or word_id >= metadata.vocabulary_count:
            raise ValueError("bigram word id is out of range")
        key = (previous_id, word_id)
        if previous_bigram is not None and previous_bigram >= key:
            raise ValueError("bigram order is not strictly increasing")
        if not _valid_probability(probability):
            raise ValueError("bigram probability is invalid")
        previous_bigram = key

    previous_trigram: tuple[int, int, int] | None = None
    for index in range(metadata.trigram_count):
        first_id, second_id, word_id, probability = TRIGRAM_STRUCT.unpack_from(
            data, metadata.trigram_offset + index * TRIGRAM_STRUCT.size
        )
        if any(
            word_index >= metadata.vocabulary_count
            for word_index in (first_id, second_id, word_id)
        ):
            raise ValueError("trigram word id is out of range")
        key = (first_id, second_id, word_id)
        if previous_trigram is not None and previous_trigram >= key:
            raise ValueError("trigram order is not strictly increasing")
        if not _valid_probability(probability):
            raise ValueError("trigram probability is invalid")
        previous_trigram = key

    return NgramMetadata(*fields, words=tuple(words))


def write_ngram(path: Path, data: bytes) -> None:
    validate_ngram(data)
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("wb") as output:
        output.write(data)

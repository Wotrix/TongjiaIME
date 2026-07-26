import math
import struct
import zlib

import pytest

from tools.ngram_builder.ngram_format import (
    BIGRAM_STRUCT,
    HEADER_STRUCT,
    TRIGRAM_STRUCT,
    UNIGRAM_STRUCT,
    VOCABULARY_STRUCT,
    compile_ngram,
    validate_ngram,
)
from tools.ngram_builder.probability import ProbabilityTables


def sample_tables() -> ProbabilityTables:
    return ProbabilityTables(
        unigram={"人工": math.log(0.5), "智能": math.log(0.25), "A": math.log(0.25)},
        bigram={("人工", "智能"): 0.0, ("A", "人工"): math.log(0.5)},
        trigram={("A", "人工", "智能"): 0.0},
    )


def with_recomputed_crc(data: bytearray) -> bytes:
    header = list(HEADER_STRUCT.unpack_from(data))
    header[15] = zlib.crc32(data[HEADER_STRUCT.size :]) & 0xFFFFFFFF
    HEADER_STRUCT.pack_into(data, 0, *header)
    return bytes(data)


def test_record_sizes_match_cpp_v1_layout():
    assert HEADER_STRUCT.size == 112
    assert VOCABULARY_STRUCT.size == 16
    assert UNIGRAM_STRUCT.size == 8
    assert BIGRAM_STRUCT.size == 12
    assert TRIGRAM_STRUCT.size == 16


def test_compile_and_validate_complete_v1_model():
    data = compile_ngram(("智能", "A", "人工"), sample_tables(), order=3)
    metadata = validate_ngram(data)

    assert metadata.magic == b"NIANGRM\0"
    assert metadata.version == 1
    assert metadata.vocabulary_count == metadata.unigram_count == 3
    assert metadata.bigram_count == 2
    assert metadata.trigram_count == 1
    assert metadata.words == tuple(sorted(("智能", "A", "人工"), key=lambda word: word.encode("utf-8")))
    assert zlib.crc32(data[112:]) & 0xFFFFFFFF == metadata.content_crc32
    assert all(offset % 8 == 0 for offset in metadata.section_offsets)


@pytest.mark.parametrize(
    ("order", "bigram_count", "trigram_count"),
    [(1, 0, 0), (2, 2, 0), (3, 2, 1)],
)
def test_compile_respects_order_sections(order: int, bigram_count: int, trigram_count: int):
    metadata = validate_ngram(compile_ngram(("人工", "智能", "A"), sample_tables(), order))

    assert metadata.order == order
    assert metadata.bigram_count == bigram_count
    assert metadata.trigram_count == trigram_count


def test_validator_rejects_corrupt_version_crc_and_offset():
    valid = bytearray(compile_ngram(("人工", "智能", "A"), sample_tables(), 3))

    wrong_version = bytearray(valid)
    struct.pack_into("<I", wrong_version, 8, 2)
    with pytest.raises(ValueError, match="version"):
        validate_ngram(bytes(wrong_version))

    wrong_crc = bytearray(valid)
    wrong_crc[-1] ^= 0x01
    with pytest.raises(ValueError, match="CRC"):
        validate_ngram(bytes(wrong_crc))

    wrong_offset = bytearray(valid)
    header = list(HEADER_STRUCT.unpack_from(wrong_offset))
    header[9] += 1
    HEADER_STRUCT.pack_into(wrong_offset, 0, *header)
    with pytest.raises(ValueError, match="offset"):
        validate_ngram(bytes(wrong_offset))


def test_validator_rejects_out_of_range_id_and_nonfinite_probability():
    valid = compile_ngram(("人工", "智能", "A"), sample_tables(), 3)
    metadata = validate_ngram(valid)

    bad_id = bytearray(valid)
    struct.pack_into("<I", bad_id, metadata.bigram_offset, metadata.vocabulary_count)
    with pytest.raises(ValueError, match="bigram word id"):
        validate_ngram(with_recomputed_crc(bad_id))

    bad_probability = bytearray(valid)
    struct.pack_into("<f", bad_probability, metadata.unigram_offset + 4, float("nan"))
    with pytest.raises(ValueError, match="probability"):
        validate_ngram(with_recomputed_crc(bad_probability))


def test_validator_rejects_unsorted_ngram_records():
    valid = compile_ngram(("人工", "智能", "A"), sample_tables(), 3)
    metadata = validate_ngram(valid)
    corrupted = bytearray(valid)
    first = bytes(corrupted[metadata.bigram_offset : metadata.bigram_offset + BIGRAM_STRUCT.size])
    second_start = metadata.bigram_offset + BIGRAM_STRUCT.size
    second = bytes(corrupted[second_start : second_start + BIGRAM_STRUCT.size])
    corrupted[metadata.bigram_offset : metadata.bigram_offset + BIGRAM_STRUCT.size] = second
    corrupted[second_start : second_start + BIGRAM_STRUCT.size] = first

    with pytest.raises(ValueError, match="bigram order"):
        validate_ngram(with_recomputed_crc(corrupted))

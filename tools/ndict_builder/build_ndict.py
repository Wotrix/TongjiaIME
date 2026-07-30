"""Build deterministic NianIME ndict v1 production dictionaries."""

from __future__ import annotations

import argparse
import array
import binascii
import hashlib
import json
import struct
from collections import deque
from pathlib import Path
from typing import Callable, Iterable


MAGIC = b"NIANDCT\0"
VERSION = 1
LITTLE_ENDIAN = 0x01020304
HEADER = struct.Struct("<8sIIIIQQIIQQ32sII")
SECTION = struct.Struct("<IIQQQII")
TERMINAL = struct.Struct("<QII")
ENTRY = struct.Struct("<QIIII")

SECTION_BASE = 1
SECTION_CHECK = 2
SECTION_TERMINAL = 3
SECTION_ENTRY = 4
SECTION_WORD_BLOB = 5
SECTION_METADATA = 6
SECTION_PREFIX_TOP_K_RANGE = 7
SECTION_PREFIX_TOP_K_ENTRY = 8
SECTION_ENTRY_TERMINAL_STATE = 9
SECTION_JIANPIN_INDEX = 10
SECTION_JIANPIN_BLOB = 11
DICT_TYPES = {"core": 1, "tech": 2, "en": 3}
SECTION_SPARSE_TERMINAL = 12
SPARSE_TERMINAL = struct.Struct("<III")  # state, entry_begin, entry_count

PREFIX_TOP_K = 10
PREFIX_TOP_K_RANGE = struct.Struct("<IHH")
JIANPIN_RECORD = struct.Struct("<QIIQQII")
# Optimized v2 records (compact)
JIANPIN_RECORD_V2 = struct.Struct("<QIIQI")  # jianpin_offset, jianpin_length, entry_index, pinyin_offset, pinyin_length
PREFIX_TOP_K_RANGE_V2 = struct.Struct("<IH")  # range_begin, range_count (no padding)


def _align8(value: int) -> int:
    return (value + 7) & ~7


def _code(character: str) -> int:
    if "a" <= character <= "z":
        return ord(character) - ord("a") + 1
    raise ValueError(f"unsupported pinyin character: {character!r}")


def _read_entries(source: Path) -> dict[str, list[tuple[str, int, str]]]:
    merged: dict[tuple[str, str], tuple[int, str]] = {}
    with source.open("r", encoding="utf-8", newline="") as input_file:
        for line_number, raw_line in enumerate(input_file, 1):
            tokens = raw_line.strip().split()
            if not tokens or tokens[0].startswith("#"):
                continue
            if len(tokens) < 3:
                raise ValueError(f"{source}:{line_number}: expected word, pinyin, frequency")
            word = tokens[0]
            syllables = [syllable.lower() for syllable in tokens[1:-1]]
            key = "".join(syllables)
            if not word or not key or not key.isascii() or not key.isalpha():
                raise ValueError(f"{source}:{line_number}: invalid word or pinyin")
            jianpin = "".join(syllable[0] for syllable in syllables)
            try:
                frequency = int(tokens[-1])
            except ValueError as error:
                raise ValueError(f"{source}:{line_number}: invalid frequency") from error
            if not 0 < frequency <= 0xFFFFFFFF:
                raise ValueError(f"{source}:{line_number}: frequency out of range")
            existing = merged.get((key, word))
            if existing is None or frequency > existing[0] or (
                    frequency == existing[0] and jianpin < existing[1]):
                merged[(key, word)] = (frequency, jianpin)

    grouped: dict[str, list[tuple[str, int, str]]] = {}
    for (key, word), (frequency, jianpin) in merged.items():
        grouped.setdefault(key, []).append((word, frequency, jianpin))
    for values in grouped.values():
        values.sort(key=lambda value: (-value[1], value[0], value[2]))
    return grouped


def _ensure_size(buffers: Iterable[array.array], required: int) -> None:
    for buffer in buffers:
        if len(buffer) < required:
            buffer.extend(array.array(buffer.typecode, [0]) * (required - len(buffer)))


def _build_dat(keys: list[str], payload_ranges: list[tuple[int, int]]) -> tuple[array.array, array.array, array.array, array.array, list[int]]:
    base = array.array("I", [0, 0])
    check = array.array("I", [0, 0])
    terminal_begin = array.array("Q", [0, 0])
    terminal_count = array.array("I", [0, 0])
    buffers = (base, check, terminal_begin, terminal_count)
    queue: deque[tuple[int, int, int, int]] = deque([(1, 0, len(keys), 0)])
    state_order: list[int] = []
    next_free = 2

    while queue:
        state, start, end, depth = queue.popleft()
        state_order.append(state)
        cursor = start
        if cursor < end and len(keys[cursor]) == depth:
            entry_begin, entry_count = payload_ranges[cursor]
            terminal_begin[state] = entry_begin
            terminal_count[state] = entry_count
            cursor += 1

        groups: list[tuple[int, int, int]] = []
        while cursor < end:
            label = _code(keys[cursor][depth])
            group_end = cursor + 1
            while group_end < end and len(keys[group_end]) > depth and _code(keys[group_end][depth]) == label:
                group_end += 1
            groups.append((label, cursor, group_end))
            cursor = group_end
        if not groups:
            continue

        minimum_label = groups[0][0]
        while True:
            while next_free < len(check) and check[next_free] != 0:
                next_free += 1
            candidate = max(1, next_free - minimum_label)
            targets = [candidate + label for label, _, _ in groups]
            _ensure_size(buffers, max(targets) + 1)
            if all(check[target] == 0 for target in targets):
                break
            next_free += 1

        base[state] = candidate
        for label, group_start, group_end in groups:
            child = candidate + label
            check[child] = state
            queue.append((child, group_start, group_end, depth + 1))

    return base, check, terminal_begin, terminal_count, state_order


def _build_prefix_top_k(
    base: array.array,
    check: array.array,
    terminal_begin: array.array,
    terminal_count: array.array,
    state_order: list[int],
    entries: list[tuple[str, int]],
    entry_keys: list[str],
) -> tuple[bytes, bytes, bytes]:
    """Build O(1) per-DAT-state prefix result ranges without a Python trie."""
    state_count = len(base)
    first_child = array.array("I", [0]) * state_count
    next_sibling = array.array("I", [0]) * state_count
    for child in range(2, state_count):
        parent = check[child]
        if parent == 0:
            continue
        next_sibling[child] = first_child[parent]
        first_child[parent] = child

    range_begin = array.array("I", [0]) * state_count
    range_count = array.array("B", [0]) * state_count
    top_k_entries = array.array("I")
    entry_terminal_states = array.array("I", [0]) * len(entries)

    def priority(entry_index: int) -> tuple[int, str, str]:
        word, frequency = entries[entry_index]
        return (-frequency, word, entry_keys[entry_index])

    for state in reversed(state_order):
        candidates: list[int] = []
        terminal_start = terminal_begin[state]
        terminal_end = terminal_start + terminal_count[state]
        for entry_index in range(terminal_start, min(terminal_end, terminal_start + PREFIX_TOP_K)):
            entry_terminal_states[entry_index] = state
            candidates.append(entry_index)
        for entry_index in range(terminal_start + PREFIX_TOP_K, terminal_end):
            entry_terminal_states[entry_index] = state

        child = first_child[state]
        while child != 0:
            child_start = range_begin[child]
            child_end = child_start + range_count[child]
            candidates.extend(top_k_entries[child_start:child_end])
            child = next_sibling[child]

        candidates.sort(key=priority)
        selected = candidates[:PREFIX_TOP_K]
        range_begin[state] = len(top_k_entries)
        range_count[state] = len(selected)
        top_k_entries.extend(selected)

    for state in range(1, state_count):
        terminal_start = terminal_begin[state]
        terminal_end = terminal_start + terminal_count[state]
        for entry_index in range(terminal_start, terminal_end):
            entry_terminal_states[entry_index] = state

    range_blob = bytearray(state_count * PREFIX_TOP_K_RANGE_V2.size)
    for state in range(state_count):
        PREFIX_TOP_K_RANGE_V2.pack_into(
            range_blob,
            state * PREFIX_TOP_K_RANGE_V2.size,
            range_begin[state],
            range_count[state],
        )
    return bytes(range_blob), top_k_entries.tobytes(), entry_terminal_states.tobytes()


def _build_jianpin_index(
    entries: list[tuple[str, int]],
    entry_keys: list[str],
    entry_jianpins: list[str],
) -> tuple[bytes, bytes]:
    """Build a sorted first-letter-per-syllable index over existing entries."""
    ordered_indices = sorted(
        range(len(entries)),
        key=lambda index: (
            entry_jianpins[index],
            -entries[index][1],
            entries[index][0],
            entry_keys[index],
        ),
    )
    blob = bytearray()
    index_blob = bytearray()
    for entry_index in ordered_indices:
        encoded_jianpin = entry_jianpins[entry_index].encode("ascii")
        encoded_pinyin = entry_keys[entry_index].encode("ascii")
        jianpin_offset = len(blob)
        blob.extend(encoded_jianpin)
        pinyin_offset = len(blob)
        blob.extend(encoded_pinyin)
        index_blob.extend(JIANPIN_RECORD_V2.pack(
            jianpin_offset,
            len(encoded_jianpin),
            entry_index,
            pinyin_offset,
            len(encoded_pinyin),
        ))
    return bytes(index_blob), bytes(blob)


def _append_section(blob: bytearray, payload: bytes, section_type: int, count: int, stride: int) -> tuple[int, int, int, int, int, int]:
    offset = _align8(len(blob))
    blob.extend(b"\0" * (offset - len(blob)))
    blob.extend(payload)
    return (section_type, 0, offset, len(payload), count, stride, 0)


def build_ndict(source: Path, output: Path, dictionary_type: str) -> None:
    if dictionary_type not in DICT_TYPES:
        DICT_TYPES[dictionary_type] = len(DICT_TYPES) + 1
        if False: raise ValueError(f"unknown dictionary type: {dictionary_type}")
    source_bytes = source.read_bytes()
    grouped = _read_entries(source)
    keys = sorted(grouped)

    entries: list[tuple[str, int]] = []
    entry_keys: list[str] = []
    entry_jianpins: list[str] = []
    payload_ranges: list[tuple[int, int]] = []
    for key in keys:
        start = len(entries)
        entries.extend((word, frequency) for word, frequency, _ in grouped[key])
        entry_keys.extend([key] * len(grouped[key]))
        entry_jianpins.extend(jianpin for _, _, jianpin in grouped[key])
        payload_ranges.append((start, len(grouped[key])))

    base, check, terminal_begin, terminal_count, state_order = _build_dat(keys, payload_ranges)
    prefix_top_k_ranges, prefix_top_k_entries, entry_terminal_states = _build_prefix_top_k(
        base, check, terminal_begin, terminal_count, state_order, entries, entry_keys)
    jianpin_index, jianpin_blob = _build_jianpin_index(
        entries, entry_keys, entry_jianpins)
    word_blob = bytearray()
    entry_blob = bytearray()
    for word, frequency in entries:
        encoded_word = word.encode("utf-8")
        entry_blob.extend(ENTRY.pack(len(word_blob), len(encoded_word), frequency, DICT_TYPES[dictionary_type] - 1, DICT_TYPES[dictionary_type]))
        word_blob.extend(encoded_word)
    # Build sparse terminal: only for states that have entries
    sparse_terminal_data = bytearray()
    sparse_terminal_count = 0
    for state_idx in range(len(terminal_begin)):
        if terminal_count[state_idx] > 0:
            sparse_terminal_data.extend(SPARSE_TERMINAL.pack(
                state_idx, terminal_begin[state_idx], terminal_count[state_idx]))
            sparse_terminal_count += 1
    terminal_blob = bytes(sparse_terminal_data)

    metadata = json.dumps(
        {"dictionary_type": dictionary_type,
         "jianpin": "first-letter-per-source-syllable-v1",
         "normalization": "ascii-concatenated-pinyin-v1"},
        ensure_ascii=True,
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    section_count = 11
    blob = bytearray(HEADER.size + section_count * SECTION.size)
    sections = [
        _append_section(blob, base.tobytes(), SECTION_BASE, len(base), 4),
        _append_section(blob, check.tobytes(), SECTION_CHECK, len(check), 4),
        _append_section(blob, bytes(terminal_blob), SECTION_SPARSE_TERMINAL, sparse_terminal_count, SPARSE_TERMINAL.size),
        _append_section(blob, bytes(entry_blob), SECTION_ENTRY, len(entries), ENTRY.size),
        _append_section(blob, bytes(word_blob), SECTION_WORD_BLOB, len(word_blob), 1),
        _append_section(blob, metadata, SECTION_METADATA, len(metadata), 1),
        _append_section(blob, prefix_top_k_ranges, SECTION_PREFIX_TOP_K_RANGE, len(base), PREFIX_TOP_K_RANGE_V2.size),
        _append_section(blob, prefix_top_k_entries, SECTION_PREFIX_TOP_K_ENTRY, len(prefix_top_k_entries) // 4, 4),
        _append_section(blob, entry_terminal_states, SECTION_ENTRY_TERMINAL_STATE, len(entries), 4),
        _append_section(blob, jianpin_index, SECTION_JIANPIN_INDEX,
                        len(entries), JIANPIN_RECORD_V2.size),
        _append_section(blob, jianpin_blob, SECTION_JIANPIN_BLOB,
                        len(jianpin_blob), 1),
    ]
    for index, section in enumerate(sections):
        SECTION.pack_into(blob, HEADER.size + index * SECTION.size, *section)

    checksum = binascii.crc32(blob[HEADER.size:]) & 0xFFFFFFFF
    header = HEADER.pack(
        MAGIC, VERSION, HEADER.size, LITTLE_ENDIAN, DICT_TYPES[dictionary_type],
        len(entries), len(keys), section_count, 0, HEADER.size, len(blob),
        hashlib.sha256(source_bytes).digest(), checksum, 0,
    )
    blob[:HEADER.size] = header
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_bytes(blob)


def read_ndict(path: Path) -> dict[str, object]:
    data = path.read_bytes()
    header = HEADER.unpack_from(data)
    if header[0] != MAGIC or header[1] != VERSION or header[2] != HEADER.size or header[3] != LITTLE_ENDIAN:
        raise ValueError("invalid ndict header")
    if header[10] != len(data) or (binascii.crc32(data[HEADER.size:]) & 0xFFFFFFFF) != header[12]:
        raise ValueError("invalid ndict checksum")
    sections = {}
    for index in range(header[7]):
        section = SECTION.unpack_from(data, header[9] + index * SECTION.size)
        sections[section[0]] = section
    base_section = sections[SECTION_BASE]
    check_section = sections[SECTION_CHECK]
    terminal_section = sections.get(SECTION_SPARSE_TERMINAL)
    entry_section = sections[SECTION_ENTRY]
    word_section = sections[SECTION_WORD_BLOB]
    prefix_range_section = sections.get(SECTION_PREFIX_TOP_K_RANGE)
    prefix_entry_section = sections.get(SECTION_PREFIX_TOP_K_ENTRY)
    entry_state_section = sections.get(SECTION_ENTRY_TERMINAL_STATE)
    jianpin_index_section = sections.get(SECTION_JIANPIN_INDEX)
    jianpin_blob_section = sections.get(SECTION_JIANPIN_BLOB)
    base = array.array("I")
    base.frombytes(data[base_section[2]:base_section[2] + base_section[3]])
    check = array.array("I")
    check.frombytes(data[check_section[2]:check_section[2] + check_section[3]])

    def lookup(key: str) -> list[dict[str, object]]:
        state = 1
        for character in key:
            child = base[state] + _code(character)
            if child >= len(check) or check[child] != state:
                return []
            state = child
        # Use sparse terminal lookup
        found = False
        lo, hi = 0, terminal_section[4]
        while lo < hi:
            mid = lo + (hi - lo) // 2
            rec_state, _, _ = SPARSE_TERMINAL.unpack_from(data, terminal_section[2] + mid * SPARSE_TERMINAL.size)
            if rec_state < state:
                lo = mid + 1
            else:
                hi = mid
        if lo < terminal_section[4]:
            rec_state, entry_begin, entry_count = SPARSE_TERMINAL.unpack_from(data, terminal_section[2] + lo * SPARSE_TERMINAL.size)
            if rec_state == state:
                result = []
                for index in range(entry_begin, entry_begin + entry_count):
                    word_offset, word_length, frequency, _, _ = ENTRY.unpack_from(data, entry_section[2] + index * ENTRY.size)
                    word = data[word_section[2] + word_offset:word_section[2] + word_offset + word_length].decode('utf-8')
                    result.append({'word': word, 'frequency': frequency})
                return result
        return []

    def prefix_lookup(key: str, limit: int = PREFIX_TOP_K) -> list[dict[str, object]]:
        if limit <= 0:
            return []
        state = 1
        for character in key:
            child = base[state] + _code(character)
            if child >= len(check) or check[child] != state:
                return []
            state = child
        if (prefix_range_section is None or prefix_entry_section is None or
                entry_state_section is None or limit > PREFIX_TOP_K):
            raise ValueError("prefix top-k section unavailable")
        entry_begin, entry_count = PREFIX_TOP_K_RANGE_V2.unpack_from(
            data, prefix_range_section[2] + state * PREFIX_TOP_K_RANGE_V2.size)
        result = []
        for index in range(entry_begin, entry_begin + min(entry_count, limit)):
            entry_index = struct.unpack_from("<I", data, prefix_entry_section[2] + index * 4)[0]
            terminal_state = struct.unpack_from("<I", data, entry_state_section[2] + entry_index * 4)[0]
            entry = ENTRY.unpack_from(data, entry_section[2] + entry_index * ENTRY.size)
            word = data[word_section[2] + entry[0]:word_section[2] + entry[0] + entry[1]].decode("utf-8")
            result.append({"word": word, "frequency": entry[2], "state": terminal_state})
        return result

    def jianpin_lookup(key: str, limit: int = 10) -> list[dict[str, object]]:
        if limit <= 0 or jianpin_index_section is None or jianpin_blob_section is None:
            return []
        encoded_key = key.encode("ascii")
        record_count = jianpin_index_section[4]
        first = 0
        last = record_count
        while first < last:
            middle = first + (last - first) // 2
            record = JIANPIN_RECORD_V2.unpack_from(
                data, jianpin_index_section[2] + middle * JIANPIN_RECORD_V2.size)
            record_key = data[
                jianpin_blob_section[2] + record[0]:
                jianpin_blob_section[2] + record[0] + record[1]
            ]
            if record_key < encoded_key:
                first = middle + 1
            else:
                last = middle

        result = []
        for index in range(first, min(record_count, first + limit)):
            record = JIANPIN_RECORD_V2.unpack_from(
                data, jianpin_index_section[2] + index * JIANPIN_RECORD_V2.size)
            record_key = data[
                jianpin_blob_section[2] + record[0]:
                jianpin_blob_section[2] + record[0] + record[1]
            ]
            if record_key != encoded_key:
                break
            entry = ENTRY.unpack_from(
                data, entry_section[2] + record[2] * ENTRY.size)
            word = data[word_section[2] + entry[0]:word_section[2] + entry[0] + entry[1]].decode("utf-8")
            pinyin = data[
                jianpin_blob_section[2] + record[3]:
                jianpin_blob_section[2] + record[3] + record[4]
            ].decode("ascii")
            result.append({"word": word, "pinyin": pinyin, "frequency": entry[2]})
        return result

    return {
        "entry_count": header[5],
        "key_count": header[6],
        "lookup": lookup,
        "prefix_lookup": prefix_lookup,
        "jianpin_lookup": jianpin_lookup,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--type", choices=list(DICT_TYPES.keys()), required=True, dest="dictionary_type")
    args = parser.parse_args()
    build_ndict(args.source, args.output, args.dictionary_type)
    parsed = read_ndict(args.output)
    print(f"entries={parsed['entry_count']} keys={parsed['key_count']} output={args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

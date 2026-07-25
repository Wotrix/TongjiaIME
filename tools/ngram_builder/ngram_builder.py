#!/usr/bin/env python3
"""Builds an mmap-friendly NianIME .ngram model from whitespace-tokenized UTF-8 text."""

import argparse
import collections
import math
import struct
import zlib

MAGIC = b"NIANGRM\0"
VERSION = 1
BYTE_ORDER = 0x01020304
HEADER_FORMAT = "<8sIIIIQQQQQQQQQQII"
VOCAB_FORMAT = "<QII"
UNIGRAM_FORMAT = "<If"
BIGRAM_FORMAT = "<IIf"
TRIGRAM_FORMAT = "<IIIf"


def align(buffer):
    buffer.extend(b"\0" * ((-len(buffer)) % 8))


def read_sentences(path):
    with open(path, "r", encoding="utf-8") as corpus:
        for line in corpus:
            words = line.strip().split()
            if words:
                yield words


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("input", help="UTF-8 corpus; each line is whitespace-tokenized")
    parser.add_argument("output", help="output .ngram path")
    parser.add_argument("--order", type=int, choices=(1, 2, 3), default=3)
    args = parser.parse_args()

    unigram = collections.Counter()
    bigram = collections.Counter()
    trigram = collections.Counter()
    total_tokens = 0
    for words in read_sentences(args.input):
        unigram.update(words)
        total_tokens += len(words)
        if args.order >= 2:
            bigram.update(zip(words, words[1:]))
        if args.order >= 3:
            trigram.update(zip(words, words[1:], words[2:]))
    if total_tokens == 0:
        raise SystemExit("corpus contains no tokens")

    vocabulary = sorted(unigram, key=lambda word: word.encode("utf-8"))
    ids = {word: index for index, word in enumerate(vocabulary)}
    data = bytearray(struct.calcsize(HEADER_FORMAT))
    align(data)
    vocabulary_offset = len(data)
    data.extend(b"\0" * (len(vocabulary) * struct.calcsize(VOCAB_FORMAT)))
    align(data)
    vocabulary_blob_offset = len(data)
    records = []
    for word in vocabulary:
        encoded = word.encode("utf-8")
        records.append((len(data) - vocabulary_blob_offset, len(encoded), 0))
        data.extend(encoded)
    for index, record in enumerate(records):
        struct.pack_into(VOCAB_FORMAT, data,
                         vocabulary_offset + index * struct.calcsize(VOCAB_FORMAT), *record)

    align(data)
    unigram_offset = len(data)
    for word in vocabulary:
        data.extend(struct.pack(UNIGRAM_FORMAT, ids[word], math.log(unigram[word] / total_tokens)))
    align(data)
    bigram_offset = len(data)
    if args.order >= 2:
        for (previous, word), count in sorted(bigram.items(), key=lambda item: (ids[item[0][0]], ids[item[0][1]])):
            data.extend(struct.pack(BIGRAM_FORMAT, ids[previous], ids[word], math.log(count / unigram[previous])))
    align(data)
    trigram_offset = len(data)
    if args.order >= 3:
        for (first, second, word), count in sorted(trigram.items(), key=lambda item: (ids[item[0][0]], ids[item[0][1]], ids[item[0][2]])):
            context_count = bigram[(first, second)]
            data.extend(struct.pack(TRIGRAM_FORMAT, ids[first], ids[second], ids[word], math.log(count / context_count)))

    header_size = struct.calcsize(HEADER_FORMAT)
    content_crc32 = zlib.crc32(data[header_size:]) & 0xFFFFFFFF
    struct.pack_into(HEADER_FORMAT, data, 0, MAGIC, VERSION, header_size, BYTE_ORDER, args.order,
                     len(vocabulary), len(vocabulary), len(bigram) if args.order >= 2 else 0,
                     len(trigram) if args.order >= 3 else 0, vocabulary_offset,
                     vocabulary_blob_offset, unigram_offset, bigram_offset, trigram_offset,
                     len(data), content_crc32, 0)
    with open(args.output, "wb") as output:
        output.write(data)


if __name__ == "__main__":
    main()

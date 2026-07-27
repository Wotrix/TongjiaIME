#!/usr/bin/env python3
"""Backward-compatible positional CLI for the modular N-gram builder."""

import argparse
from pathlib import Path
import sys

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ngram_builder.counter import count_corpus, discover_inputs
from tools.ngram_builder.ngram_format import NgramMetadata, compile_ngram, validate_ngram, write_ngram
from tools.ngram_builder.probability import calculate_probabilities, select_vocabulary
from tools.ngram_builder.tokenizer import PretokenizedTokenizer


def build_legacy(input_path: Path, output_path: Path, order: int = 3) -> NgramMetadata:
    input_path = Path(input_path)
    output_path = Path(output_path)
    paths = discover_inputs(input_path)
    if not paths:
        raise ValueError("corpus contains no .txt input files")
    root = input_path if input_path.is_dir() else input_path.parent
    tokenizer = PretokenizedTokenizer()

    raw_counts = count_corpus(paths, root, tokenizer, order=1)
    vocabulary = select_vocabulary(raw_counts.unigram)
    if not vocabulary:
        raise ValueError("corpus contains no tokens")
    retained_counts = count_corpus(
        paths,
        root,
        tokenizer,
        order=order,
        selected_vocabulary=set(vocabulary),
    )
    tables = calculate_probabilities(retained_counts, order=order)
    data = compile_ngram(vocabulary, tables, order)
    write_ngram(output_path, data)
    return validate_ngram(data)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("input", help="UTF-8 corpus; each line is whitespace-tokenized")
    parser.add_argument("output", help="output .ngram path")
    parser.add_argument("--order", type=int, choices=(1, 2, 3), default=3)
    args = parser.parse_args()

    try:
        build_legacy(Path(args.input), Path(args.output), args.order)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

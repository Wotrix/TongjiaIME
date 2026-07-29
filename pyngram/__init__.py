"""pyngram — Standalone .ngram language model toolkit.

Core modules:
  format     .ngram v1 binary compiler, validator, and info
  evaluate   Holdout perplexity evaluator
  counter    N-gram counter
  probability MLE probability tables
  builder    Unified build pipeline
"""

from pyngram import format
from pyngram import runtime
from pyngram.format import (
    compile_ngram, validate_ngram, load_ngram, write_ngram, ngram_info,
    NgramMetadata, ProbabilityTables, CountSet,
)

__version__ = "0.1.0"
__all__ = ["format", "compile_ngram", "validate_ngram", "load_ngram",
           "write_ngram", "ngram_info", "NgramMetadata",
           "ProbabilityTables", "CountSet",
           "runtime", "NgramModel", "SentenceScore"]
from pyngram.runtime import NgramModel, SentenceScore

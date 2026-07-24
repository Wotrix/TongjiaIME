"""Public source-adapter interface for the offline NLF builder."""

from sources.common import SourceEntry
from sources.jieba_source import read_jieba
from sources.rime_source import read_rime
from sources.thuocl_source import read_thuocl_source

__all__ = (
    "SourceEntry",
    "read_jieba",
    "read_rime",
    "read_thuocl_source",
)

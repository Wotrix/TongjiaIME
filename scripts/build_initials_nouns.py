"""Build the optional two-initial noun shortlist from calibrated counts and jieba tags."""
from collections import defaultdict
from pathlib import Path

import jieba
from pypinyin import lazy_pinyin


def build(data: Path):
    # POS tags only. Every promoted word must also exist under its full reading in tjdict.
    lexicon = Path(jieba.__file__).parent / "dict.txt"
    nouns = {w for w, _, pos in (row.split() for row in lexicon.read_text(encoding="utf8").splitlines())
             if pos == "n" and len(w) == 2}
    buckets = defaultdict(list)
    with (data / "calibrated_word_freq.tsv").open(encoding="utf8") as source:
        for line in source:
            if line.partition("\t")[0] not in nouns:
                continue
            word, _, freq, _, _, _, boundary, *_ = line.split("\t")
            if int(freq) < 300 or float(boundary) < 0.25:
                continue
            parts = lazy_pinyin(word)
            if len(parts) != 2 or not all(p.isascii() and p.isalpha() for p in parts):
                continue
            weight = int(freq) * float(boundary) ** 2
            buckets[parts[0][0] + parts[1][0]].append((weight, word, "'".join(parts)))
    dest = data / "neural/initials/nouns.tsv"
    dest.parent.mkdir(parents=True, exist_ok=True)
    with dest.open("w", encoding="utf8", newline="\n") as output:
        for key, entries in sorted(buckets.items()):
            terms = [word + ":" + py for _, word, py in sorted(entries, reverse=True)[:192]]
            print(key, *terms, sep="\t", file=output)


if __name__ == "__main__":
    build(Path(__file__).resolve().parents[1] / "data")

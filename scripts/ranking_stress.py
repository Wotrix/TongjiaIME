"""Generate a reproducible offline ranking stress set and compare rank_probe logs.

Run from the workspace root. No user history or training data is exported.
"""
import argparse
import hashlib
import json
import re
import subprocess
from collections import defaultdict
from pathlib import Path

DEFAULT = Path("target/rank-check")
LEXICON = Path("data/dicts/cat_wanxiang_v1822.dict.yaml")
CASES = Path("data/eval/ranking_scenarios.tsv")
ERRORS = ("duplicate", "missing", "swap", "neighbor")


def seed(s):
    return int.from_bytes(hashlib.sha256(s.encode()).digest()[:8], "big")


def distort(key, case):
    # Interior keys only. Keep the shape of the rest of the word.
    row = {c: line for line in ("qwertyuiop", "asdfghjkl", "zxcvbnm") for c in line}
    for i in sorted(range(1, len(key)-1), key=lambda n: seed(case + key + str(n))):
        a, b = key[:i], key[i+1:]
        ch = key[i]
        if case == "duplicate":
            yield a + ch + ch + b
        elif case == "missing":
            yield a + b
        elif case == "swap" and ch != b[0]:
            yield a + b[0] + ch + b[1:]
        elif case == "neighbor":
            line = row[ch]
            j = line.index(ch)
            for pos in (j-1, j+1):
                if 0 <= pos < len(line):
                    yield a + line[pos] + b


def generate(path, validation):
    source = defaultdict(dict)
    for line in LEXICON.read_text(encoding="utf-8-sig").splitlines():
        if line.startswith("#") or line.count("\t") != 2:
            continue
        word, py, weight = line.split("\t")
        key = py.replace(" ", "")
        if re.fullmatch("[a-z]+", key) and weight.isdecimal():
            source[key][word] = int(weight)
    # Select unique words and keys. Exclude exact alternative spellings from synthetic errors.
    used = set(source)
    words = set()
    rows = []
    for key in sorted(source, key=lambda k: (-max(source[k].values()) // 3000, seed(k))):
        if not 6 <= len(key) <= 16 or len(source[key]) != 1:
            continue
        word = next(iter(source[key]))
        if word in words or not re.fullmatch("[一-龥]{2,4}", word):
            continue
        case = ERRORS[len(words) % len(ERRORS)]
        variant = next((v for v in distort(key, case) if v not in used), None)
        if not variant:
            continue
        used.add(variant)
        words.add(word)
        rows.extend([("lexicon", "", key, word), (case, "", variant, word)])
        if len(words) == (6000 if validation else 5000):
            break
    if validation:
        rows = rows[10000:]
    if len(rows) != (2000 if validation else 10000):
        raise ValueError("insufficient distinct keys")
    if not validation:
        for line in CASES.read_text(encoding="utf8").splitlines():
            if line and not line.startswith("#"):
                group, context, raw, word = line.split("\t")
                rows.append((group, context, raw, word))
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes("".join("\t".join(r) + "\n" for r in rows).encode())
    print(len(rows), "queries", hashlib.sha256(path.read_bytes()).hexdigest())


def read_log(path, rows):
    results = [json.loads(line) for line in path.read_text(encoding="utf8").splitlines()]
    if len(results) != len(rows):
        raise ValueError(f"incomplete log {path}: {len(results)}/{len(rows)}")
    for i, ((group, _, _, gold), r) in enumerate(zip(rows, results)):
        if r["id"] != i or group != r["group"]:
            raise ValueError(f"misaligned row {i}")
        head = r["head"]
        pos = next((j for j, w in enumerate(head, 1) if w in gold.split(",")), 9)
        if min(r["rank"] or 9, 9) != pos:
            raise ValueError(f"wrong gold at row {i}")
    return results


def report(path, logs):
    rows = [s.split("\t") for s in path.read_text(encoding="utf8").splitlines()]
    before = read_log(logs[0], rows)
    after = read_log(logs[-1], rows)
    metrics = defaultdict(lambda: [0]*7)
    lost = []
    for (group, ctx, raw, gold), a, b in zip(rows, before, after):
        x, y = a["rank"] or 999, b["rank"] or 999
        counts = metrics[group]
        for i, v in enumerate((1, x == 1, y == 1, x <= 8, y <= 8, y == 1 < x, x == 1 < y)):
            counts[i] += v
        if x == 1 < y or x <= 8 < y:
            lost.append([group, ctx, raw, gold, *b["head"]])
    print("group n top1_before top1_after top8_before top8_after gained lost")
    for name, values in metrics.items():
        print(name, *values)
    if len(logs) == 2:
        logs[-1].with_suffix(".losses.tsv").write_text(
            "".join("\t".join(r)+"\n" for r in lost), encoding="utf8")


    return metrics


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", type=Path)
    parser.add_argument("--validation", action="store_true", help="next 1,000 distinct words and their typos")
    parser.add_argument("--probe", type=Path, help="run a compiled rank_probe on a freshly generated suite")
    parser.add_argument("--check", action="store_true", help="enforce per-group Top1 and Top8 counts")
    parser.add_argument("logs", nargs="*", type=Path)
    args = parser.parse_args()
    if len(args.logs) > 2 or (args.logs and args.probe):
        parser.error("supply --probe or up to two rank_probe logs")
    if args.check and (args.validation or not (args.logs or args.probe)):
        parser.error("--check requires the main suite and a result log or --probe")
    suite = args.suite or DEFAULT / ("validation.tsv" if args.validation else "suite.tsv")
    if not args.logs:
        generate(suite, args.validation)
    if args.probe:
        log = suite.with_suffix(".jsonl")
        subprocess.run([str(args.probe.resolve()), str(suite), str(log), "data/neural", "full"],
                       check=True)
        args.logs = [log]
    if args.logs:
        metrics = report(suite, args.logs)
        if args.check:
            # Reference counts for the bundled dictionary and unbounded local 8x448 model.
            expected = {
                "lexicon": (5000, 4969, 5000), "duplicate": (1250, 1184, 1221),
                "missing": (1250, 772, 1117), "swap": (1250, 1191, 1212),
                "neighbor": (1250, 1078, 1201), "scenario": (40, 40, 40),
            }
            for group, (n, top1, top8) in expected.items():
                counts = metrics[group]
                if counts[0] != n or counts[2] < top1 or counts[4] < top8:
                    raise SystemExit(f"rank regression in {group}")

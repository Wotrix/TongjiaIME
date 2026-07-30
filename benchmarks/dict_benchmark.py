"""NianIME Dictionary Benchmark — mmap load + query performance."""
from __future__ import annotations

import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools" / "ndict_builder"))
from build_ndict import read_ndict

WARMUP = 3
REPEAT = 10

TEST_WORDS = [
    ("普通词", ["nihao", "zhongguo", "beijing", "tianqi", "renmin",
                "gongzuo", "xuexi", "shenghuo", "wenxue", "yinyue"]),
    ("长词", ["rengongzhineng", "jiqixuexi", "shenduxuexi",
              "ziranyuyanchuli", "shujukexue", "jisuanjikexue"]),
    ("技术词", ["bianyiqi", "caozuoxitong", "shujuku",
               "suanfa", "wangluoxieyi", "weifuwujiagou"]),
]

PREFIX_TESTS = ["n", "zh", "b", "r", "s", "ji", "sh", "x"]
JIANPIN_TESTS = ["nh", "zg", "bj", "rgzn", "jqxx", "sdkx"]


def format_time(seconds: float) -> str:
    if seconds < 1e-6:
        return f"{seconds * 1e9:.1f} ns"
    if seconds < 1e-3:
        return f"{seconds * 1e6:.1f} us"
    if seconds < 1:
        return f"{seconds * 1e3:.1f} ms"
    return f"{seconds:.2f} s"


def run_lookup(ndict: dict, words: list[str], n: int) -> tuple[float, int]:
    t0 = time.perf_counter()
    total_results = 0
    for _ in range(n):
        for w in words:
            r = ndict["lookup"](w)
            total_results += len(r)
    elapsed = time.perf_counter() - t0
    return elapsed / (n * len(words)), total_results // (n * len(words))


def run_prefix(ndict: dict, prefixes: list[str], n: int) -> float:
    t0 = time.perf_counter()
    for _ in range(n):
        for p in prefixes:
            ndict["prefix_lookup"](p, 10)
    elapsed = time.perf_counter() - t0
    return elapsed / (n * len(prefixes))


def run_jianpin(ndict: dict, jianpins: list[str], n: int) -> float:
    t0 = time.perf_counter()
    for _ in range(n):
        for jp in jianpins:
            ndict["jianpin_lookup"](jp, 10)
    elapsed = time.perf_counter() - t0
    return elapsed / (n * len(jianpins))


def main() -> int:
    ndict_path = ROOT / "data" / "dictionary" / "runtime" / "core.ndict"
    if not ndict_path.is_file():
        print(f"ERROR: ndict not found at {ndict_path}")
        return 1

    print("=== NianIME Dictionary Benchmark ===\n")
    print(f"File: core.ndict ({ndict_path.stat().st_size / 1024 / 1024:.0f} MB)\n")

    t_load = time.perf_counter()
    ndict = read_ndict(ndict_path)
    t_load = time.perf_counter() - t_load

    entry_count = ndict["entry_count"]
    key_count = ndict["key_count"]
    print(f"Entries: {entry_count:,}  Keys: {key_count:,}")
    print(f"Load (mmap + validate): {format_time(t_load)}\n")

    agg = {}
    for label, words in TEST_WORDS:
        t_per, avg_results = run_lookup(ndict, words, REPEAT + WARMUP)
        # Re-measure without warmup influence
        t_per, avg_results = run_lookup(ndict, words, REPEAT)
        agg[f"Lookup ({label})"] = (t_per, f"{avg_results}")
        print(f"  {label:8s}: {format_time(t_per)}/query ({avg_results} results avg)")

    print()
    t_prefix = run_prefix(ndict, PREFIX_TESTS, REPEAT + WARMUP)
    t_prefix = run_prefix(ndict, PREFIX_TESTS, REPEAT)
    agg["Prefix Top-K"] = (t_prefix, "K=10")
    print(f"  Prefix:   {format_time(t_prefix)}/query (Top-10)")

    t_jianpin = run_jianpin(ndict, JIANPIN_TESTS, REPEAT + WARMUP)
    t_jianpin = run_jianpin(ndict, JIANPIN_TESTS, REPEAT)
    agg["Jianpin"] = (t_jianpin, "K=10")
    print(f"  Jianpin:  {format_time(t_jianpin)}/query (Top-10)\n")

    # Markdown table
    print("## Benchmark Results\n")
    print("| Test | Time | Note |")
    print("|------|------|------|")
    print(f"| Load (mmap) | {format_time(t_load)} | {entry_count:,} entries, {key_count:,} keys |")
    for name, (t_val, note) in agg.items():
        print(f"| {name} | {format_time(t_val)} | {note} |")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

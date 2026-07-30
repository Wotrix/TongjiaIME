"""NianIME Pipeline Benchmark — end-to-end input processing."""
from __future__ import annotations

import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools" / "ndict_builder"))
from build_ndict import read_ndict

TEST_INPUTS = [
    "nihao",
    "zhongguo",
    "beijing",
    "rengongzhineng",
    "jiqixuexi",
    "xuexijishu",
    "shanghaidaxue",
    "biancheng",
]


def format_time(seconds: float) -> str:
    if seconds < 1e-6:
        return f"{seconds * 1e9:.1f} ns"
    if seconds < 1e-3:
        return f"{seconds * 1e6:.1f} us"
    if seconds < 1:
        return f"{seconds * 1e3:.1f} ms"
    return f"{seconds:.2f} s"


def stage_lookup(ndict: dict, pinyin: str) -> tuple[int, float]:
    """Candidate Generator simulation: exact + prefix lookup."""
    t0 = time.perf_counter()
    exact = ndict["lookup"](pinyin)
    prefix = ndict["prefix_lookup"](pinyin, 10)
    t1 = time.perf_counter()
    total = len(exact) + len(prefix)
    return total, t1 - t0


def main() -> int:
    ndict_path = ROOT / "data" / "dictionary" / "runtime" / "core.ndict"
    if not ndict_path.is_file():
        print(f"ERROR: ndict not found at {ndict_path}")
        return 1

    print("=== NianIME Pipeline Benchmark ===\n")
    ndict = read_ndict(ndict_path)

    REPEAT = 100
    print(f"Pipeline test (each input x{REPEAT} iterations):\n")
    print("| Input            | Candidates | Avg Time |")
    print("|------------------|------------|----------|")

    for pinyin in TEST_INPUTS:
        warmup = [stage_lookup(ndict, pinyin) for _ in range(3)]
        t_total = 0.0
        total_cands = 0
        for _ in range(REPEAT):
            n, t = stage_lookup(ndict, pinyin)
            total_cands += n
            t_total += t
        avg_time = t_total / REPEAT
        avg_cands = total_cands // REPEAT
        print(f"| {pinyin:16s} | {avg_cands:10d} | {format_time(avg_time):>8s} |")

    print()
    test_count = len(TEST_INPUTS) * REPEAT
    t_start = time.perf_counter()
    for _ in range(REPEAT):
        for pinyin in TEST_INPUTS:
            stage_lookup(ndict, pinyin)
    t_total = time.perf_counter() - t_start
    print(f"Throughput: {test_count / t_total:.0f} queries/sec")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

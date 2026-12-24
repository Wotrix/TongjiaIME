"""Compare labelled top-five and compact first-page results on the same dictionary. Only public synthetic cases are read."""
import argparse
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
Q = ROOT / "target/quality"
EVAL = ROOT / "data/eval"


def read_labels(name):
    items = {}
    for line in (EVAL / f"quality_{name}.tsv").read_text("utf-8-sig").splitlines():
        if not line or line.startswith('#'):
            continue
        raw, good, bad = line.split('\t')
        def parse(text):
            return set() if text == '-' else set(text.split('|'))
        if raw in items or parse(good) & parse(bad):
            raise ValueError(f"ambiguous labels: {raw}")
        items[raw] = parse(good), parse(bad)
    return items


def run(exe, cases, out, model, mode):
    subprocess.run([exe, cases, out, model, mode], cwd=ROOT, check=True)
    return [json.loads(s) for s in out.read_text('utf-8').splitlines()]


def compare(labels, old, new, label, check):
    if len(old) != len(new) or len(new) != len(labels) or not labels:
        raise ValueError("missing rows")
    for i, (raw, a, b) in enumerate(zip(labels, old, new)):
        if a["id"] != i or b["id"] != i or a["input"] != raw:
            raise ValueError(f"{label} input mismatch at row {i}")

    def hits(rows, col):
        return {(raw, word) for raw, r in zip(labels, rows) for word in r["head"][:5]
                if word in labels[raw][col]}
    before, after = hits(old, 1), hits(new, 1)
    good = hits(old, 0)
    lost = good - hits(new, 0)
    changes = [raw for raw, a, b in zip(labels, old, new) if a["head"][:1] != b["head"][:1]]
    def noisy(entries):
        return len({raw for raw, _ in entries})
    print(f"{label} n={len(labels)} top1_changed={len(changes)} "
          f"retained={len(good)-len(lost)}/{len(good)} "
          f"flagged_words={len(before)}->{len(after)} "
          f"flagged_inputs={noisy(before)}->{noisy(after)}")
    if lost or changes or after - before:
        print("lost", sorted(lost), "first", changes, "new flags", sorted(after - before))
    if check and (lost or changes or not good or not before or after - before
                  or len(after) >= len(before) or noisy(after) >= noisy(before)):
        raise SystemExit(f"{label}: quality regression")


def compact_report(labels, rows, tag, check):
    for raw, row in zip(labels, rows):
        if row["input"] != raw or not 1 <= row["visible"] <= min(7, row["count"]):
            raise ValueError(f"{tag}: invalid compact page for {raw}")

    def hits(col, compact):
        return {(raw, word)
                for raw, r in zip(labels, rows)
                for word in r["head"][:r["visible"] if compact else 7]
                if word in labels[raw][col]}

    visible = hits(0, True)
    flagged = hits(1, True)
    print(f"{tag} compact_good={len(visible)}/{len(hits(0, False))} "
          f"compact_flagged={len(flagged)}/{len(hits(1, False))}")
    if check and flagged:
        raise SystemExit(f"{tag}: known bad candidates on first page: {sorted(flagged)}")
    # A first page showing just the top word would evade the negative labels.
    minimum = 0.75 if tag.endswith("-plain") else 0.90
    if check and len(visible) < minimum * len(hits(0, False)):
        raise SystemExit(f"{tag}: too many useful alternatives require expansion")


def replay_contexts(exe, model, labels, tag, check):
    # These are stress contexts. A labelled phrase may be legitimate in a new
    # sentence, so report the suspect pairs separately for review.
    contexts = ("我想", "刚才说的", "今天", "。")
    inputs = [(ctx, raw) for ctx in contexts for raw in labels]
    cases = Q / f"{tag}-contexts.tsv"
    cases.write_text("".join(f"context\t{ctx}\t{raw}\t-\n" for ctx, raw in inputs), "utf-8")
    rows = run(exe, cases, Q / f"{tag}-contexts.jsonl", model, "compact")
    flagged = first = useful = 0
    problems = []
    for (ctx, raw), row in zip(inputs, rows, strict=True):
        if raw != row["input"]:
            raise ValueError(f"{tag}: context replay order mismatch")
        page = row["head"][:row["visible"]]
        good, bad = labels[raw]
        useful += len(good.intersection(page))
        for word in sorted(bad.intersection(page)):
            problems.append((ctx, raw, word))
            flagged += 1
        first += bool(page and page[0] in bad)
    print(f"{tag} contexts={len(rows)} good={useful} flagged={flagged} flagged_first={first}")
    if check and model != "-" and problems:
        raise SystemExit(f"{tag}: context first-page regressions: {problems}")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--probe", required=True, type=Path)
    p.add_argument("--check", action="store_true")
    p.add_argument("--plain", action="store_true")
    p.add_argument("--contexts", action="store_true", help="Report additional context replays")
    args = p.parse_args()
    model = '-' if args.plain else 'data/neural'
    Q.mkdir(parents=True, exist_ok=True)
    for name in ["review", "blind", "test"]:
        labels = read_labels(name)
        tag = name + ('-plain' if args.plain else '-fast')
        cases = Q / f'{tag}.tsv'
        cases.write_text(''.join(f"{name}\t\t{raw}\t-\n" for raw in labels), 'utf-8')
        before = run(args.probe.resolve(), cases, Q / f'{tag}-before.jsonl', model, 'quality-pool')
        after = run(args.probe.resolve(), cases, Q / f'{tag}-after.jsonl', model, 'compact')
        compare(labels, before, after, tag, args.check)
        compact_report(labels, after, tag, args.check)
        if args.contexts:
            replay_contexts(args.probe.resolve(), model, labels, tag, args.check)


if __name__ == '__main__':
    main()

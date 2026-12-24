"""生成混拼候选训练输入。隔离全部测试集按键和目标，按目标分组，不接触本机历史。"""
import argparse
import subprocess
from collections import defaultdict
from hashlib import sha256
from itertools import product
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / 'target/quality'
SEEDS = ROOT / 'scripts/quality_phrases.tsv'


def main():
    args = argparse.ArgumentParser()
    args.add_argument("--probe", type=Path, help="rank_probe executable")
    args.add_argument("--public-root", type=Path, help="public build containing data/tongjia.tjdict")
    opts = args.parse_args()
    if bool(opts.probe) != bool(opts.public_root):
        args.error("--public-root and --probe must be used together")
    blocked = set()
    for file in (ROOT / 'data/eval').glob('*.tsv'):
        for line in file.read_text('utf-8-sig').splitlines():
            if not line.startswith('#'):
                for col in line.split('\t'):
                    blocked.update(col.replace("'", "").replace('|', ',').split(','))
    groups = defaultdict(set)
    for line in SEEDS.read_text('utf-8').splitlines():
        if not line or line.startswith('#'):
            continue
        for a, b in product(*(part.split('/') for part in line.split('\t'))):
            left, *prefix = a.split()
            right, *tail = b.split()
            assert len(left) == len(prefix) and len(right) == len(tail)
            full = ''.join(prefix + tail)
            initials = ''.join(s[0] for s in tail)
            forms = {''.join(prefix) + initials, ''.join(prefix) + tail[0] + initials[1:],
                     ''.join(prefix) + initials[:-1] + tail[-1]}
            if len(tail) >= 3:
                forms.add(''.join(s[0] for s in prefix) + initials)
            if len(full) >= 8:
                at = len(''.join(prefix)) + 1
                forms.add(full[:at] + full[at + 1:])
                forms.add(full[:at] + full[at - 1:])
            for raw in forms:
                if raw != full and 5 <= len(raw) <= 22:
                    groups[raw].add(left + right)
    rows = []
    for raw, words in sorted(groups.items()):
        if raw in blocked or words & blocked:
            continue
        # 同一目标的不同拼法不能跨集合，跨分片的歧义键跳过。
        split = {'valid' if sha256(w.encode()).digest()[0] < 48 else 'train' for w in words}
        if len(split) == 1:
            rows.append(f"{split.pop()}\t\t{raw}\t{','.join(sorted(words))}\n")
    OUT.mkdir(exist_ok=True, parents=True)
    (OUT / 'cases.tsv').write_text(''.join(rows), 'utf-8')
    print(len(rows), 'queries')
    if opts.probe:
        # rank_probe uses an in-memory user DB. Use the chosen public build for both runs.
        for name, model in (("fast", ROOT / 'data/neural'), ("plain", '-')):
            subprocess.run([opts.probe.resolve(), OUT / 'cases.tsv', OUT / f'{name}.jsonl',
                            model, 'quality-pool'], cwd=opts.public_root, check=True)


if __name__ == '__main__':
    main()

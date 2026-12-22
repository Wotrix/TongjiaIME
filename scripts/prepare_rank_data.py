"""从已有训练池按拼音分组抽样，保持目标词和输入不跨训练/验证集。"""
import gzip
import json
import hashlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / 'target' / 'rank-data'
DATA = ROOT.parent / 'experiments' / 'neural_rerank' / 'data'


def prepare():
    OUT.mkdir(exist_ok=True, parents=True)
    blocked = set()
    for name in ['recheck-1212', 'broader-1213', 'tao-neighbors', 'joint-other',
                 'joint-clean', 'homophones-probe', 'step5']:
        path = ROOT / 'target' / (name + '.tsv')
        if path.exists():
            for line in path.read_text(encoding='utf-8-sig').splitlines():
                cols = line.split('\t')
                if len(cols) >= 4:
                    blocked.update(cols[2:4])
    for path in (ROOT / 'data' / 'eval').glob('*.tsv'):
        for line in path.read_text(encoding='utf-8-sig').splitlines():
            blocked.update(line.split('\t')[:2])
    for name in ['tongjia_val_pool_v3.jsonl', 'blind_hard_80_pool.jsonl']:
        with (DATA / name).open(encoding='utf-8') as stream:
            for row in map(json.loads, stream):
                blocked.update((row['gold'], row['input']))
    keep = []
    with gzip.open(DATA / 'tongjia_train_pool_v3.jsonl.gz', 'rt', encoding='utf-8') as stream:
        for r in map(json.loads, stream):
            raw, gold = r['input'], r['gold']
            if raw in blocked or gold in blocked or not (4 <= len(gold) <= 14):
                continue
            if not raw.isascii() or not raw.isalpha() or r['bucket']=='typo_abbrev':
                continue
            if len(r['candidates']) < 2 or any(c['ed'] or c['src'] != 'Sentence' for c in r['candidates'][:2]):
                continue
            blocked.update((raw, gold))
            ctx = r['context'].replace('\n', '\\n').replace('\r', '').replace('\t',' ')
            key = hashlib.sha256(raw.encode('ascii')).digest()
            keep.append((key, f"{r['bucket']}\t{ctx}\t{raw}\t{gold}\n"))
    lines = [line for _, line in sorted(keep)[:42000]]
    if len(lines) != 42000:
        raise ValueError('Not enough distinct inputs for the fixed split')
    # part0/1 训练，part2 选模型，part3/4/5 独立复测。
    for i in range(6):
        start = i // 3 * 21000
        part = lines[start + i % 3:start + 21000:3]
        (OUT / f'part{i}.tsv').write_text(''.join(part), encoding='utf8')
    print(f'{len(lines)} unique inputs from {len(keep)} eligible rows')


if __name__ == '__main__':
    prepare()

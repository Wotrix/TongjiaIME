"""Check the public development build independently of the release dictionary."""
import os
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
MIN_CASES = {'context': 84, 'object-jp': 30, 'object-full': 30}
ROW = re.compile(r'^===\s+(\S+)\s+\|\s+Top1:\s+(\d+)/(\d+)\s+.*?\bp95\s+([\d.]+)ms', re.M)


def check(output):
    if '[init]' not in output or 'neural=on(' not in output:
        raise ValueError('Neural reranker did not load')
    scores = {key: (int(hits), int(n), float(p95)) for key, hits, n, p95 in ROW.findall(output)}
    for name, minimum in MIN_CASES.items():
        if name not in scores or scores[name][1] < minimum:
            raise ValueError(f'Missing cases for {name}')
        if scores[name][2] > 100:
            raise ValueError(f'{name} p95 exceeded 100 ms')
    hits = sum(scores[key][0] for key in MIN_CASES)
    count = sum(scores[key][1] for key in MIN_CASES)
    print(f'Public dictionary: {hits}/{count} top 1')
    if hits * 100 < count * 95:
        raise ValueError('Context top 1 below 95%')


def main():
    target = ROOT / 'target'
    folder = Path((target / 'dev-path.txt').read_text(encoding='utf8')).resolve()
    if folder.parent != target.resolve() or not folder.name.startswith('dev-'):
        raise ValueError('Expected a development build under target')
    env = dict(os.environ, TJ_DATA_DIR=str(folder / 'data'),
               ORT_DYLIB_PATH=str(folder / 'onnxruntime.dll'), TJ_DISABLE_NEURAL='0')
    for key in ('TJ_DICT_PATH', 'TJ_LM_PATH'):
        env.pop(key, None)
    result = subprocess.run([folder / 'tj-eval.exe', '--eval-context'], cwd=folder,
                            env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            encoding='utf8', errors='replace', timeout=180)
    print(result.stdout, flush=True)
    result.check_returncode()
    check(result.stdout)


if __name__ == '__main__':
    main()

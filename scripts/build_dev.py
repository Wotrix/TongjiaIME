"""Build a standalone development tree without modifying dist or registering an IME."""
import argparse
import concurrent.futures
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import zipfile

import fetch_models
from installer import package

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / 'target' / 'bootstrap-cache'
ICE = 'https://raw.githubusercontent.com/iDvel/rime-ice/a324536f15d62f0f46315c4ee93f58d01d294342/'
GRAM = 'wanxiang-lts-zh-hans.gram'
ASSETS = {
    '8105.dict.yaml': (ICE + 'cn_dicts/8105.dict.yaml',
                       '1f9a42b91dea6982baee2551981780271aeffd78876662b9c9f324e56b37b120'),
    '41448.dict.yaml': (ICE + 'cn_dicts/41448.dict.yaml',
                        '39102601365554433396fa64947010f5a15e7a2c27d22f6cce4d80775919e7bc'),
    'base.dict.yaml': (ICE + 'cn_dicts/base.dict.yaml',
                       'e8e00d7c55c0e3df7487e2750595d8c0c6ad50fff70297c6c3a345595928eae8'),
    'ext.dict.yaml': (ICE + 'cn_dicts/ext.dict.yaml',
                      '08ae8f6c5a2c1a5a4413559aad22accc4abfe40a5079b94e79319e04a36dd094'),
    'en.dict.yaml': (ICE + 'en_dicts/en.dict.yaml',
                     '1049164da983c1c5a933d6401df9a8e5f8a378b0c67b102e0f75f0a65226ec44'),
    'LICENSE': (ICE + 'LICENSE',
                '3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986'),
    GRAM: ('https://github.com/amzxyz/rime-wanxiang-data/releases/download/LTS/' + GRAM,
           'f524299e34277883f36068ec2cd036bac91d16656c39f66279c91408aa0a742b'),
    'onnxruntime.whl': (
        'https://files.pythonhosted.org/packages/a9/3e/27039badc39a1b01628b6b40b1ff1bf4a886e6dfb2f311c483606b7c86f7/'
        'onnxruntime-1.32.0-cp312-cp312-win_amd64.whl',
        'efe7456952c243a05a53d5b8732953625144642c2f3989094277f6217f0c0c40'),
    'lightgbm.whl': (
        'https://files.pythonhosted.org/packages/5e/23/f8b28ca248bb629b9e08f877dd2965d1994e1674a03d67cd10c5246da248/'
        'lightgbm-4.6.0-py3-none-win_amd64.whl',
        '37089ee95664b6550a7189d887dbf098e3eadab03537e411f52c63c121e3ba4b'),
}


def fetch(name):
    url, expected = ASSETS[name]
    dest = CACHE / name
    if dest.is_file() and fetch_models.digest(dest) == expected:
        return
    for attempt in range(3):
        try:
            with tempfile.TemporaryDirectory(dir=CACHE) as folder:
                tmp = Path(folder) / name
                with fetch_models.request(url, {}, 60) as response, tmp.open('xb') as stream:
                    if response.status != 200:
                        raise ValueError('Expected full response for ' + name)
                    shutil.copyfileobj(response, stream)
                if fetch_models.digest(tmp) != expected:
                    raise ValueError(f'SHA-256 mismatch for {name}. Check upstream version.')
                os.replace(tmp, dest)
            return
        except fetch_models.ERRORS:
            if attempt == 2:
                raise
            time.sleep(2 ** attempt)


def unpack_runtime(out, wheel, members):
    with zipfile.ZipFile(CACHE / wheel) as archive:
        for name, rel in members.items():
            dest = out / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(name) as src, dest.open('xb') as dst:
                shutil.copyfileobj(src, dst)


def build(out, edition, gram):
    CACHE.mkdir(parents=True, exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(fetch, [key for key in ASSETS if key != GRAM or not gram]))
    data = out / 'data'
    data.mkdir()
    shutil.copytree(ROOT / 'data' / 'eval', data / 'eval')
    shutil.copyfile(gram or CACHE / GRAM, data / GRAM)
    shutil.copyfile(CACHE / 'LICENSE', out / 'rime-ice-LICENSE.txt')
    unpack_runtime(out, 'onnxruntime.whl', {
        'onnxruntime/capi/onnxruntime.dll': 'onnxruntime.dll',
        'onnxruntime/LICENSE': 'onnxruntime-LICENSE.txt',
    })
    unpack_runtime(out, 'lightgbm.whl', {
        'lightgbm/bin/lib_lightgbm.dll': 'data/reranker/lib_lightgbm.dll',
        'lightgbm-4.6.0.dist-info/licenses/LICENSE': 'data/reranker/LightGBM-LICENSE.txt',
    })
    catalog = fetch_models.load('models.json')
    for pack in catalog['packages']:
        if edition == 'full' or pack['name'] == 'keyboard':
            fetch_models.install(out, catalog['tag'], pack)
    subprocess.run(['cargo', 'build', '--release', '--locked', '--workspace'],
                   check=True, cwd=ROOT, env=dict(os.environ, CARGO_TARGET_DIR=str(ROOT / 'target')))
    release = ROOT / 'target' / 'release'
    subprocess.run([release / 'tj-dict-compiler.exe', '--public', CACHE, ROOT / 'data',
                    data / 'tongjia.tjdict'], check=True, cwd=ROOT)
    for name, source in package.inputs(edition).items():
        dest = out / name
        if dest.is_file():
            continue
        if name in package.BINS:
            source = release / name
        elif name.startswith(('data/neural/', 'data/asr/', 'data/reranker/')):
            raise ValueError('Missing pinned asset: ' + name)
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, dest)
    shutil.copy2(release / 'tj-eval.exe', out)
    (out / 'manifest.json').write_text(
        '{"development":true,"edition":"' + edition + '"}\n', encoding='utf8')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--edition', choices=package.EDITIONS, default='keyboard')
    parser.add_argument('--gram', type=Path, help='Explicitly use a local LTS file for development')
    args = parser.parse_args()
    if args.gram and not args.gram.is_file():
        parser.error('local LTS file not found')
    target = ROOT / 'target'
    target.mkdir(exist_ok=True)
    path = Path(tempfile.mkdtemp(prefix='dev-' + args.edition + '-', dir=target))
    try:
        build(path, args.edition, args.gram)
    except BaseException:
        shutil.rmtree(path)
        raise
    print('Development build:', path)
    # Point to the last successful build only. Do not touch the active installation.
    (target / 'dev-path.txt').write_text(str(path), encoding='utf8')


if __name__ == '__main__':
    main()

"""Download the pinned offline model packs. Python 3.11+, no pip dependencies."""
import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
from http.client import HTTPException
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import tempfile
import time
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SAMPLE = 512 * 1024
ERRORS = (OSError, HTTPException, ValueError)


def load(name):
    return json.loads((ROOT / 'updates' / name).read_text('utf-8'))


def mirrors(tag, filename):
    templates = {'github': 'https://github.com/{}/releases',
                 'cnb': 'https://cnb.cool/{}/-/releases'}
    out = {}
    for src_file, suffix in (('model_sources.json', ''), ('sources.json', '-legacy')):
        src_path = ROOT / 'updates' / src_file
        if not src_path.is_file():
            continue
        for s in json.loads(src_path.read_text('utf-8')):
            url = (templates[s['provider']].format(s['repository'])
                   + '/download/' + tag + '/' + filename)
            if url not in out.values():
                out[s['provider'] + suffix] = url
    return out


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


class HTTPSOnly(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not newurl.startswith('https://'):
            raise ValueError('insecure redirect')
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def request(url, headers, timeout):
    req = urllib.request.Request(url, headers={'User-Agent': 'TongjiaIME', **headers})
    return urllib.request.build_opener(HTTPSOnly).open(req, timeout=timeout)


def probe(url, pack, timeout):
    size = min(SAMPLE, pack['size'])
    start = time.monotonic()
    with request(url, {'Range': f'bytes=0-{size-1}'}, timeout) as r:
        data = r.read(size)
        if r.status not in (200, 206) or hashlib.sha256(data).hexdigest() != pack['sample_sha256']:
            raise ValueError('invalid sample')
    return time.monotonic() - start


def ranked(urls, pack, measure_only=False):
    pool = ThreadPoolExecutor(max_workers=len(urls))
    pending = {pool.submit(probe, url, pack, 20 if measure_only else 6): name for name, url in urls.items()}
    failed = []
    try:
        for task in as_completed(pending):
            name = pending[task]
            try:
                elapsed = task.result()
                print(f'  {name}  {elapsed:.2f} s', flush=True)
                yield name
            except ERRORS:
                print(f'  {name}  sample unavailable')
                failed.append(name)
        # A proxy can reject Range requests but allow full GETs.
        if not measure_only:
            yield from failed
    finally:
        pool.shutdown(wait=False, cancel_futures=True)


def download(urls, pack, dest):
    for name in ranked(urls, pack):
        try:
            print(f'  downloading from {name}', flush=True)
            with request(urls[name], {}, 30) as r, dest.open('wb') as f:
                if r.status != 200:
                    raise ValueError('expected full response')
                remaining = pack['size']
                while data := r.read(min(1024 * 1024, remaining + 1)):
                    remaining -= len(data)
                    if remaining < 0:
                        raise ValueError('size overflow')
                    f.write(data)
            if remaining or digest(dest) != pack['sha256']:
                raise ValueError('file size or SHA-256 mismatch')
            return
        except ERRORS as error:
            print(f'  {name} failed ({type(error).__name__})')
    raise ValueError('no mirror delivered a verified file')


def target(root, name):
    parts = PurePosixPath(name).parts
    if (len(parts) < 3 or parts[0] != 'data' or
            parts[1] not in ('neural', 'asr', 'model-licenses') or
            any(not re.fullmatch(r'[a-zA-Z0-9_-][a-zA-Z0-9._-]*', p) for p in parts)):
        raise ValueError('invalid model path')
    path = root.joinpath(*parts)
    if path.resolve() != path:
        raise ValueError(f'linked model path: {name}')
    return path


def matches(path, wanted):
    if not path.is_file():
        return False
    if digest(path) == wanted:
        return True
    # Git can check out tracked metadata with either CRLF or LF.
    if path.suffix in ('.json', '.tsv', '.txt') and path.stat().st_size < 2000000:
        data = path.read_bytes().replace(b'\r\n', b'\n')
        return any(hashlib.sha256(d).hexdigest() == wanted
                   for d in (data, data.replace(b'\n', b'\r\n')))
    return False


def unpack(path, pack, folder):
    with zipfile.ZipFile(path) as z:
        # The pinned v1 ZIP also contains retired assets. Verify them in
        # the archive without staging or installing them on a new machine.
        retired = pack.get('archive_only', {})
        if sorted(z.namelist()) != sorted([*pack['files'], *retired]):
            raise ValueError('unexpected archive contents')
        for name, expected in retired.items():
            with z.open(name) as stream:
                if hashlib.file_digest(stream, 'sha256').hexdigest() != expected:
                    raise ValueError('bad file: ' + name)
        for name, expected in pack['files'].items():
            tmp = target(folder, name)
            tmp.parent.mkdir(parents=True, exist_ok=True)
            with z.open(name) as src, tmp.open('xb') as dst:
                shutil.copyfileobj(src, dst)
            if digest(tmp) != expected:
                raise ValueError('bad file: ' + name)


def install(root, tag, pack, check=False, force=False):
    print(pack['name'], flush=True)
    missing = []
    for name, wanted in pack['files'].items():
        path = target(root, name)
        if not matches(path, wanted):
            if path.exists() and not force and not check:
                raise ValueError(f'{name} differs; use --force to replace it')
            missing.append(name)
    if not missing:
        print('  verified')
        return True
    if check:
        print('  missing or modified:', ', '.join(missing))
        return False
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root, prefix='.tongjia-') as work:
        stage = Path(work)
        archive = stage / 'model.zip'
        download(mirrors(tag, pack['file']), pack, archive)
        unpack(archive, pack, stage)
        for name in missing:
            path = target(root, name)
            path.parent.mkdir(parents=True, exist_ok=True)
            if not force and path.exists():
                raise ValueError('file appeared during download: ' + name)
            os.replace(stage / name, path)
    print('  installed and verified')
    return True


def main():
    manifest = load('models.json')
    if manifest['schema'] != 1:
        raise ValueError('unsupported model manifest')
    packs = {p['name']: p for p in manifest['packages']}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('package', nargs='?', default='keyboard', choices=[*packs, 'full'])
    parser.add_argument('--output', type=Path, default=ROOT, help='destination project root')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--check', action='store_true', help='verify locally without networking')
    mode.add_argument('--force', action='store_true', help='replace modified model files')
    mode.add_argument('--probe', action='store_true', help='measure both sources without installing')
    args = parser.parse_args()
    ok = True
    for pack in packs.values() if args.package == 'full' else [packs[args.package]]:
        if args.probe:
            print(pack['name'])
            ok &= bool(list(ranked(mirrors(manifest['tag'], pack['file']), pack, True)))
        else:
            ok &= install(args.output.resolve(), manifest['tag'], pack, args.check, args.force)
    return 0 if ok else 1


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except (*ERRORS, zipfile.BadZipFile) as error:
        raise SystemExit(str(error)) from None

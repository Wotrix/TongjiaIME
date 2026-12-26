"""Pack an offline model directory into a verified TongjiaIME-Models release ZIP.

Python 3.11+ standard library only (zero external dependencies).

Example (Qwen3-ASR 0.6B INT8):
    python scripts/pack_model.py \\
        --name voice-large \\
        --display-name "Qwen3-ASR 0.6B" \\
        --file tongjia-qwen3-asr-0.6b-v1.zip \\
        --prefix data/asr/qwen3-asr \\
        --dir data/asr/qwen3-asr \\
        --licenses data/model-licenses/voice \\
        --out dist/models \\
        --update-manifest
"""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SAMPLE_BYTES = 512 * 1024
SKIP_SUFFIXES = ('.ort', '.tmp', '.bak', '.DS_Store')


def sha256_file(path: Path) -> str:
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def sha256_sample(path: Path, n: int = SAMPLE_BYTES) -> str:
    with path.open('rb') as f:
        return hashlib.sha256(f.read(n)).hexdigest()


def validate_rel(rel_posix: str) -> None:
    parts = PurePosixPath(rel_posix).parts
    if not parts or any(
        part in ('', '.', '..')
        or part.startswith('.')
        or not re.fullmatch(r'[a-zA-Z0-9._-]+', part)
        for part in parts
    ):
        raise ValueError(f'unsafe archive entry name: {rel_posix}')


def collect_files(src_dir: Path, prefix: str) -> list[tuple[str, Path]]:
    if not src_dir.is_dir():
        raise FileNotFoundError(f'directory not found: {src_dir}')
    clean_prefix = prefix.strip('/').replace('\\', '/')
    entries: list[tuple[str, Path]] = []
    for path in sorted(src_dir.rglob('*')):
        if not path.is_file():
            continue
        if path.name.startswith('.') or path.name.endswith(SKIP_SUFFIXES):
            continue
        rel = path.relative_to(src_dir).as_posix()
        arcname = f'{clean_prefix}/{rel}'
        validate_rel(arcname)
        entries.append((arcname, path))
    if not entries:
        raise ValueError(f'no packable files found in {src_dir}')
    return entries


def build_package(
    name: str,
    filename: str,
    src_dir: Path,
    prefix: str,
    out_dir: Path,
    licenses_dir: Path | None = None,
    license_prefix: str = 'data/model-licenses/voice',
    display_name: str | None = None,
) -> tuple[Path, dict]:
    entries = collect_files(src_dir, prefix)
    if licenses_dir is not None:
        entries.extend(collect_files(licenses_dir, license_prefix))
    entries.sort(key=lambda item: item[0])

    out_dir.mkdir(parents=True, exist_ok=True)
    archive = out_dir / filename
    files_map: dict[str, str] = {}
    with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        for arcname, disk_path in entries:
            files_map[arcname] = sha256_file(disk_path)
            zf.write(disk_path, arcname=arcname)

    entry: dict = {
        'name': name,
        'file': filename,
        'size': archive.stat().st_size,
        'sha256': sha256_file(archive),
        'sample_sha256': sha256_sample(archive),
        'files': files_map,
    }
    if display_name:
        entry['display_name'] = display_name
    return archive, entry


def update_manifest(manifest_path: Path, package_entry: dict, tag: str | None = None) -> None:
    manifest = json.loads(manifest_path.read_text('utf-8'))
    if tag:
        manifest['tag'] = tag
    packages = manifest.get('packages', [])
    replaced = False
    for idx, item in enumerate(packages):
        if item.get('name') == package_entry['name']:
            packages[idx] = package_entry
            replaced = True
            break
    if not replaced:
        packages.append(package_entry)
    manifest['packages'] = packages
    manifest_path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + '\n', 'utf-8')


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--name', required=True, help='package key in updates/models.json (e.g. voice-large)')
    parser.add_argument('--display-name', default='', help='human-facing model name (e.g. "Qwen3-ASR 0.6B")')
    parser.add_argument('--file', required=True, help='output zip filename')
    parser.add_argument('--prefix', required=True, help='archive prefix (e.g. data/asr/qwen3-asr)')
    parser.add_argument('--dir', required=True, type=Path, help='source model directory')
    parser.add_argument('--licenses', type=Path, default=None, help='optional license directory')
    parser.add_argument('--license-prefix', default='data/model-licenses/voice', help='archive prefix for licenses')
    parser.add_argument('--out', type=Path, default=ROOT / 'dist' / 'models', help='output directory for zip')
    parser.add_argument('--tag', default='', help='optional release tag override in updates/models.json')
    parser.add_argument('--update-manifest', action='store_true', help='write package entry into updates/models.json')
    args = parser.parse_args()

    archive, entry = build_package(
        name=args.name,
        filename=args.file,
        src_dir=args.dir,
        prefix=args.prefix,
        out_dir=args.out,
        licenses_dir=args.licenses,
        license_prefix=args.license_prefix,
        display_name=args.display_name.strip() or None,
    )
    print(f'Packed {archive} ({entry["size"]:,} bytes, {len(entry["files"])} files)')
    print(f'  sha256       : {entry["sha256"]}')
    print(f'  sample_sha256: {entry["sample_sha256"]}')
    if args.update_manifest:
        manifest_path = ROOT / 'updates' / 'models.json'
        update_manifest(manifest_path, entry, tag=args.tag.strip() or None)
        print(f'Updated {manifest_path}')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

"""Create a fresh, allowlisted Windows payload. Never copy the running dist."""
from pathlib import Path
import argparse
import hashlib
import json
import re
import os
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "target" / "installer"
BUILD = ROOT / "target" / "beta-build" / "release"
BINS = "tj-win-svc.exe tj-win-ui.exe tj-settings.exe tj_win_tsf.dll tj_ffi.dll".split()
DATA = """
tongjia.tjdict wanxiang-lts-zh-hans.gram en_gloss.tsv umode_radicals.tsv
neural/model.json neural/vocab.json neural/lm_step_v2.ort neural/disc_step.ort neural/disc_vocab.txt
neural/initials/model.json neural/initials/vocab.json neural/initials/lm_step.ort neural/initials/nouns.tsv
neural/tons/nnlm.json neural/tons/nnlm_step.ort neural/tons/nnlm_tokenizer.bin
asr/vad/silero_vad.onnx asr/x-asr/tokens.txt asr/x-asr/encoder.int8.onnx
asr/x-asr/decoder.onnx asr/x-asr/joiner.int8.onnx
opencc/STCharacters.txt opencc/STPhrases.txt
reranker/lib_lightgbm.dll reranker/LightGBM-LICENSE.txt
wubi/NOTICE.md wubi/cangjie3.dict.yaml wubi/cangjie5.base.dict.yaml wubi/cangjie5.ext.dict.yaml
wubi/cangjie6.dict.yaml wubi/flypy.full.char.dict.yaml wubi/flypy.primary.dict.yaml
wubi/flypy.secondary.dict.yaml wubi/wubi06.dict.yaml wubi/wubi86.dict.yaml wubi/wubi98.dict.yaml
""".split()


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def version():
    v = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8-sig"))["workspace"]["package"]["version"]
    m = re.fullmatch(r"(\d+\.\d+\.\d+)(?:-(beta|rc)\.([1-9]\d*))?", v)
    if not m:
        raise ValueError("Expected a release, beta.N or rc.N")
    serial = int(m[3] or 0)
    if serial > 29999:
        raise ValueError("Invalid prerelease serial")
    return v, m[1] + "." + str({None: 65535, "beta": 0, "rc": 30000}[m[2]] + serial)


EDITIONS = ("full", "keyboard")


def inputs(edition="full"):
    if edition not in EDITIONS:
        raise ValueError("Unrecognized edition")
    # VAD also serves user-configured voice providers. Only exclude the offline
    # speech recognizer and the optional background language model.
    data = [name for name in DATA if edition == "full" or
            not name.startswith(("asr/x-asr/", "neural/tons/"))]
    files = {name: BUILD / name for name in BINS}
    files.update({f"data/{name}": ROOT / "data" / name for name in data})
    files.update({name: ROOT / name for name in ["LICENSE", "NOTICE.md", "PRIVACY.md", "TERMS.md"]})
    files["onnxruntime.dll"] = ROOT / "data/neural/onnxruntime.dll"
    files["manage.ps1"] = ROOT / "scripts/installer/manage.ps1"
    return files


def check_paths(path):
    data = path.read_bytes().lower()
    private = {str(ROOT), str(Path.home()), "C:\\Users\\"}
    private.update(os.environ.get(k, "") for k in ("CARGO_HOME", "RUSTUP_HOME"))
    for root in filter(None, private):
        for form in (root, root.replace("\\", "/")):
            if any(form.lower().encode(enc) in data for enc in ("utf8", "utf-16-le")):
                raise ValueError("Local build path in " + path.name)


def audit(folder, expected_edition=None):
    paths = list(folder.rglob("*"))
    if any(p.is_symlink() or getattr(p.stat(), "st_file_attributes", 0) & 0x400 for p in paths):
        raise ValueError("Unexpected link in package")
    found = {p.relative_to(folder).as_posix() for p in paths if p.is_file()}
    if "manifest.json" not in found:
        raise ValueError("Missing manifest, found: " + str(found))
    meta = json.loads((folder / "manifest.json").read_text(encoding="utf8"))
    edition = meta.get("edition", "full")  # Compatibility with the first full build.
    if expected_edition is not None and edition != expected_edition:
        raise ValueError("Unexpected installer edition")
    files = inputs(edition)
    names = set(files) | {"manifest.json"}
    if found != names:
        raise ValueError("Unexpected or missing files: " + str(found ^ names))
    if meta["version"] != version()[0] or meta["numeric"] != version()[1] or set(meta["files"]) != set(files):
        raise ValueError("Version or file list does not match the source")
    for bin_name in BINS:
        check_paths(folder / bin_name)
    for name, src in files.items():
        if not src.stat().st_size or digest(src) != meta["files"][name] or digest(folder / name) != meta["files"][name]:
            raise ValueError("Mismatched or empty file: " + name)
    print("Verified", len(found), "files,", sum(p.stat().st_size for p in paths if p.is_file()), "bytes")
    return meta


def stage(edition="full"):
    v, num = version()
    OUT.mkdir(parents=True, exist_ok=True)
    base = Path(tempfile.mkdtemp(prefix=v+"-"+edition+"-", dir=OUT))
    folder = base / "payload"
    hashes = {}
    for name, src in inputs(edition).items():
        dest = folder / name
        dest.parent.mkdir(exist_ok=True, parents=True)
        if src.is_symlink() or not src.is_file():
            raise ValueError("Invalid build input: " + name)
        shutil.copy2(src, dest)
        hashes[name] = digest(dest)
    manifest = folder / "manifest.json"
    meta = dict(version=v, numeric=num, files=hashes)
    if edition != "full":
        meta["edition"] = edition
    manifest.write_text(json.dumps(meta, indent=2, sort_keys=True), "utf8")
    audit(folder, edition)
    # The installer only sees individually enumerated files, even if staging is modified later.
    rows = []
    for name in sorted([*hashes, "manifest.json"]):
        parent = Path(name).parent
        dest = r"{app}\versions\{#BuildId}" + ("" if str(parent) == "." else "\\" + str(parent))
        rows.append(f'Source: "{folder / name}"; DestDir: "{dest}"; Flags: ignoreversion')
    rows[-1] += "; AfterInstall: ActivatePackage"
    (base / "files.iss").write_bytes(("\n".join(rows)+"\n").encode("utf-8-sig"))
    print(base)
    return base


def compile_package(base, iscc, expected_edition=None):
    v, num = version()
    meta = audit(base / "payload", expected_edition)
    edition = meta.get("edition", "full")
    manifest_hash = digest(base / "payload/manifest.json")
    build = v + "-" + manifest_hash[:12]
    label = "Keyboard-" if edition == "keyboard" else ""
    name = "TongjiaIME-" + label + "Setup-" + v + "-x64"
    exe = base / (name+".exe")
    if exe.exists():
        raise FileExistsError(exe)
    subprocess.run([iscc, "/Qp", "/O"+str(base), "/F"+name, "/DAppVer="+v, "/DFileVer="+num,
                    "/DEdition="+edition, "/DBuildId="+build, "/DManifestHash="+manifest_hash, "/DStage="+str(base),
                    str(ROOT / "scripts/installer/tongjia.iss")], check=True)
    installer_hash = digest(exe)
    (base / (name+".exe.sha256")).write_text(installer_hash+"  "+exe.name+"\n","ascii")
    (base / "release.json").write_text(json.dumps(dict(build=build, version=meta["version"], edition=edition,
            file=exe.name, sha256=installer_hash, manifest_sha256=manifest_hash, size=exe.stat().st_size),
            indent=2),"utf8")
    print(exe, installer_hash)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--edition", choices=EDITIONS)
    parser.add_argument("--audit", type=Path)
    parser.add_argument("--compile", type=Path)
    parser.add_argument("--iscc", default=r"C:\Program Files (x86)\Inno Setup 6\ISCC.exe")
    args = parser.parse_args()
    if args.audit:
        audit(args.audit.resolve(), args.edition)
    elif args.compile:
        compile_package(args.compile.resolve(), args.iscc, args.edition)
    else:
        stage(args.edition or "keyboard")

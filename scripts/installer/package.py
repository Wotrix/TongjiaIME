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

if __package__:
    from . import online
else:
    import online

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "target" / "installer"
BUILD = ROOT / "target" / "beta-build" / "release"
SCHEMES = {
    "full": "全拼",
    "xiaohe": "小鹤双拼",
    "ziranma": "自然码",
    "microsoft": "微软双拼",
    "shoudao": "首道双拼",
    "zhineng_abc": "智能 ABC",
    "pinyin_jiajia": "拼音加加",
    "xiaohe_yinxing": "小鹤音形",
    "wubi86": "五笔 86",
    "wubi98": "五笔 98",
    "wubi06": "新世纪五笔",
    "cangjie3": "仓颉三代",
    "cangjie5": "仓颉五代",
    "cangjie6": "仓颉六代",
}
BINS = "tj-win-svc.exe tj-win-ui.exe tj-settings.exe tj_win_tsf.dll tj_ffi.dll".split()
DATA = """
tongjia.tjdict wanxiang-lts-zh-hans.gram en_gloss.tsv umode_radicals.tsv
neural/model.json neural/vocab.json neural/lm_step_v2.ort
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


PROFILES = {
    "keyboard": (),
    "voice": ("voice",),
    "context": ("context",),
    "full": ("voice", "context"),
}


def group(name):
    if name.startswith("data/asr/x-asr/"):
        return "voice"
    if name.startswith("data/neural/tons/"):
        return "context"
    return "base"


def profile_of(meta):
    edition = meta.get("edition", "full")
    if edition not in EDITIONS:
        raise ValueError("Unrecognized edition")
    profile = meta.get("profile", edition)
    if profile not in PROFILES or (profile == "keyboard") != (edition == "keyboard"):
        raise ValueError("Invalid model profile")
    return profile


def inputs(edition="full", profile=None):
    if edition not in EDITIONS:
        raise ValueError("Unrecognized edition")
    enabled = PROFILES[profile_of({"edition": edition, "profile": profile or edition})]
    # VAD is shared with cloud providers and stays in the base keyboard.
    data = [name for name in DATA if group("data/" + name) in ("base", *enabled)]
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


def audit(folder, expected_edition=None, expected_profile=None):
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
    profile = profile_of(meta)
    if expected_profile is not None and expected_profile != profile:
        raise ValueError("Unexpected model selection")
    files = inputs(edition, profile)
    extra = online.licenses(profile) if meta.get("online") is True else {}
    names = set(files) | set(extra) | {"manifest.json"}
    if found != names:
        raise ValueError("Unexpected or missing files: " + str(found ^ names))
    if meta["version"] != version()[0] or meta["numeric"] != version()[1] or set(meta["files"]) != set(files) | set(extra):
        raise ValueError("Version or file list does not match the source")
    for name, sha in extra.items():
        if meta["files"][name] != sha or digest(folder / name) != sha:
            raise ValueError("Invalid model license: " + name)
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
    print(base)
    return base


def layout(base, meta, network=False):
    """Generate every allowed manifest from the audited payload, never from user input."""
    folder = base / "payload"
    edition = meta.get("edition", "full")
    if profile_of(meta) != edition:
        raise ValueError("Expected an entire installer payload")
    variants = ["keyboard"] if edition == "keyboard" else list(PROFILES)
    rows, macros, profiles = [], [], {}
    macros.append('#define SchemeKeys "' + ",".join(SCHEMES) + '"')
    root = r"{app}\versions\{code:SelectedBuild}"
    remote = online.setup(base, meta, rows, macros, root) if network else set()
    # Development installs keep local dictionaries and models, including untracked files.
    # Mark program rows explicitly so the temporary development stage can skip remote data.
    program_rows = set()
    # Separate solid blocks let Setup seek past deselected large models.
    for block in ("base", "voice", "context"):
        names = sorted(name for name in meta["files"] if group(name) == block and name not in remote)
        for i, name in enumerate(names):
            parent = Path(name).parent
            dest = root if str(parent) == "." else root + "\\" + str(parent)
            flags = "ignoreversion solidbreak" if not i else "ignoreversion"
            line = f'Source: "{folder / name}"; DestDir: "{dest}"; Flags: {flags}'
            if block != "base":
                line += f"; Check: HasModel('{block}')"
            if name in BINS or name == "manage.ps1":
                program_rows.add(len(rows))
            rows.append(line)
    for i, profile in enumerate(variants):
        channel = "keyboard" if profile == "keyboard" else "full"
        files = inputs(channel, profile)
        selected = {name: meta["files"][name] for name in files}
        variant = dict(version=meta["version"], numeric=meta["numeric"], files=selected)
        if network:
            variant["online"] = True
            selected.update(online.licenses(profile))
        if channel == "keyboard":
            variant["edition"] = channel
        if profile != channel:
            variant["profile"] = profile
        path = base / ("manifest-" + profile + ".json")
        path.write_text(json.dumps(variant, indent=2, sort_keys=True), encoding="utf8")
        sha = digest(path)
        if not network and profile == edition and sha != digest(folder / "manifest.json"):
            raise ValueError("Default manifest changed")
        build = meta["version"] + "-" + sha[:12]
        size = sum((folder / name).stat().st_size for name in files) + path.stat().st_size
        profiles[profile] = dict(build=build, size=size, manifest_sha256=sha, edition=channel)
        macros.extend([f'#define Id_{profile} "{build}"', f'#define Hash_{profile} "{sha}"'])
        flags = "ignoreversion solidbreak" if not i else "ignoreversion"
        if profile == "keyboard":
            program_rows.add(len(rows))
        rows.append(f'Source: "{path}"; DestDir: "{root}"; DestName: "manifest.json"; '
                    f"Flags: {flags}; Check: UseProfile('{profile}'); AfterInstall: ActivatePackage")
    for i, row in enumerate(rows):
        if i in program_rows:
            continue
        if "; Check: " in row:
            rows[i] = row.replace("; Check: ", "; Check: not DevelopmentUpdate and ", 1)
        else:
            rows[i] += "; Check: not DevelopmentUpdate"
    for filename, lines in [("files.iss", rows), ("profiles.iss", macros)]:
        (base / filename).write_bytes(("\n".join(lines) + "\n").encode("utf-8-sig"))
    return profiles


def build_wizard(out, preview=False, network=False):
    wizard = ROOT / "scripts/installer/wizard"
    exe = out / ("Tongjia-WPF-Preview.exe" if preview else "TongjiaWizard.exe")
    display = version()[0].replace("-beta.", " Beta ").replace("-rc.", " RC ")
    if network:
        display += "   ·   在线安装"
    framework = Path(os.environ["SystemRoot"]) / "Microsoft.NET/Framework64/v4.0.30319"
    (out / "Version.txt").write_text(display, "utf8")
    (out / "Schemes.txt").write_text("|".join(SCHEMES.values()), "utf8")
    refs = ["PresentationCore", "PresentationFramework", "WindowsBase"]
    resources = {
        "Logo.png": ROOT / "docs/assets/logo.png", "Window.xaml": wizard / "Window.xaml",
        "Terms": ROOT / "TERMS.md", "Privacy": ROOT / "PRIVACY.md",
        "License": ROOT / "LICENSE", "NoticeFile": ROOT / "NOTICE.md",
        "Version": out / "Version.txt", "Schemes": out / "Schemes.txt",
    }
    subprocess.run([
        framework / "csc.exe", "/nologo", "/target:winexe", "/optimize+", "/codepage:65001",
        *(["/define:PREVIEW"] if preview else []),
        "/out:" + str(exe),
        "/win32icon:" + str(ROOT / "crates/tj-win-svc/res/tongjia_logo.ico"),
        "/r:System.Xaml.dll",
        *["/r:" + str(framework / "WPF" / (name + ".dll")) for name in refs],
        *[f"/resource:{path},{name}" for name, path in resources.items()],
        wizard / "Wizard.cs", wizard / "Reader.cs",
    ], check=True)
    check_paths(exe)
    return exe


def stage_webview2(base, offline=False):
    """Keep Microsoft's installer in setup only, outside the installed payload."""
    name = "MicrosoftEdgeWebView2RuntimeInstallerX64.exe" if offline else "MicrosoftEdgeWebview2Setup.exe"
    link = "2124701" if offline else "2124703"
    cache = OUT / "webview2" / name
    cache.parent.mkdir(parents=True, exist_ok=True)
    staged = base / name
    if cache.is_file():
        shutil.copyfile(cache, staged)
    else:
        subprocess.run(["curl.exe", "--fail", "--location", "--silent", "--show-error",
                        "--proto", "=https", "--proto-redir", "=https", "--retry", "2",
                        "--connect-timeout", "15", "--max-time", "600", "--output", str(staged),
                        "https://go.microsoft.com/fwlink/p/?LinkId=" + link], check=True)
    checksum = digest(staged)
    pin = ("3676000d661ef2532b384d985c4e508862f3f7c0426a9e7c66895c28d9f0c8ac" if offline else
           "63e5bf691a7ef836950a28ab98dca63a0572bdadabe15a69588e61cf7f1812a1")
    if checksum != pin:
        raise ValueError("WebView2 installer changed. Verify the new Microsoft binary and update the pin.")
    # Check the actual staged file, including cache hits, before compiling.
    ps = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    subprocess.run([ps, "-NoProfile", "-NonInteractive", "-Command",
                    "$ErrorActionPreference='Stop'; $env:PSModulePath=[IO.Path]::Combine($PSHOME,'Modules'); $s=Get-AuthenticodeSignature -LiteralPath $env:TJ_WEBVIEW2; "
                    "if ($s.Status -ne 'Valid' -or $s.SignerCertificate.GetNameInfo('SimpleName',$false) "
                    "-ne 'Microsoft Corporation') {throw 'Invalid WebView2 publisher'}"],
                   env={**os.environ, "TJ_WEBVIEW2": str(staged)}, check=True)
    if not cache.exists():
        with tempfile.TemporaryDirectory(dir=cache.parent) as scratch:
            candidate = Path(scratch) / name
            shutil.copyfile(staged, candidate)
            candidate.replace(cache)
    return name, checksum


def compile_package(base, iscc, expected_edition=None, fast=False, offline_webview2=False, network=False):
    v, num = version()
    meta = audit(base / "payload", expected_edition)
    edition = meta.get("edition", "full")
    if network and offline_webview2:
        raise ValueError("Conflicting installation modes")
    profiles = layout(base, meta, network)
    webview, webview_hash = stage_webview2(base, offline_webview2)
    build_wizard(base, network=network)
    def emit(target, folder):
        folder.mkdir(exist_ok=True)
        label = "Keyboard-" if target == "keyboard" else ""
        name = "TongjiaIME-" + label + "Setup-" + v + "-x64"
        exe = folder / (name+".exe")
        if exe.exists():
            raise FileExistsError(exe)
        choices = ["/DKeyboardDefault"] if network and target == "keyboard" else []
        subprocess.run([iscc, "/Qp", "/O"+str(folder), "/F"+name, "/DAppVer="+v, "/DFileVer="+num,
                        "/DWebViewFile="+webview, "/DWebViewHash="+webview_hash,
                        "/DEdition="+edition, "/DStage="+str(base), *choices, *(["/DFastExtract"] if fast else []),
                        str(ROOT / "scripts/installer/tongjia.iss")], check=True)
        installer_hash = digest(exe)
        (folder / (name+".exe.sha256")).write_text(installer_hash+"  "+exe.name+"\n","ascii")
        # Keep the update channel separate from the fresh installation profile.
        default_profile = "context" if target == "full" else "keyboard"
        variant = profiles[default_profile]
        release = dict(build=variant["build"], version=v, edition=target, file=exe.name,
                       default_profile=default_profile,
                       sha256=installer_hash, manifest_sha256=variant["manifest_sha256"],
                       size=exe.stat().st_size, profiles=profiles)
        (folder / "release.json").write_text(json.dumps(release, indent=2), "utf8")
        print(exe, installer_hash)

    emit(edition, base)
    if network:
        # Beta 1 accepts only the two traditional names and cannot parse a new edition.
        emit("keyboard", base / "keyboard")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--edition", choices=EDITIONS)
    parser.add_argument("--profile", choices=PROFILES)
    parser.add_argument("--audit", type=Path)
    parser.add_argument("--compile", type=Path)
    parser.add_argument("--fast", action="store_true", help="Prefer shorter installation over a smaller download")
    parser.add_argument("--online", action="store_true", help="Download checksum-pinned data packages from CNB")
    parser.add_argument("--offline-webview2", action="store_true", help="Bundle Microsoft x64 standalone setup")
    parser.add_argument("--iscc", default=r"C:\Program Files (x86)\Inno Setup 6\ISCC.exe")
    args = parser.parse_args()
    if args.audit:
        audit(args.audit.resolve(), args.edition, args.profile)
    elif args.compile:
        compile_package(args.compile.resolve(), args.iscc, args.edition, args.fast, args.offline_webview2, args.online)
    else:
        stage(args.edition or "keyboard")

"""Create the CNB data archives and a pinned inventory for the online setup."""
from pathlib import Path
import hashlib
import json
import re
import shutil
import zipfile

ROOT = Path(__file__).resolve().parents[2]
ORIGIN = "https://cnb.cool/NTZ-333/TongjiaIME/-/releases/download"
LIBRARIES = {"keyboard": "base", "tons": "context", "voice": "voice"}
DATA = {
    "grammar": ["data/wanxiang-lts-zh-hans.gram", "NOTICE.md"],
    "dictionary": ["data/tongjia.tjdict", "LICENSE"],
}


def catalog():
    return json.loads((ROOT / "updates/models.json").read_bytes())


def licenses(profile):
    return {key: sha for pack in catalog()["packages"]
            if pack["name"] in LIBRARIES
            and (LIBRARIES[pack["name"]] in ("base", profile) or profile == "full")
            for key, sha in pack["files"].items() if key.startswith("data/model-licenses/")}


def verify_entry(item):
    if not re.fullmatch(r"[a-zA-Z0-9._-]+\.zip", item["file"]) or not re.fullmatch(
            r"[a-zA-Z0-9_-][a-zA-Z0-9._-]*", item["tag"]):
        raise ValueError("Invalid online archive name")
    if not re.fullmatch(r"[0-9a-f]{64}", item["sha256"]) or not 0 < item["size"] < 2**31:
        raise ValueError("Invalid online archive digest or size")
    if not item["files"]:
        raise ValueError("Empty archive")
    if item["files"].keys() & item.get("archive_only", {}).keys():
        raise ValueError("Overlapping archive members")
    for name in (*item["files"], *item.get("archive_only", {})):
        if not re.fullmatch(r"[a-zA-Z0-9._/-]+", name) or any(
                p in ("", ".", "..") for p in name.split("/")):
            raise ValueError("Invalid online member path")


def check_archive(path, item):
    verify_entry(item)
    if path.stat().st_size != item["size"]:
        raise ValueError("Incorrect transfer size")
    with path.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != item["sha256"]:
            raise ValueError("Incorrect archive checksum")
    with zipfile.ZipFile(path) as z:
        members = {**item["files"], **item.get("archive_only", {})}
        if sorted(z.namelist()) != sorted(members):
            raise ValueError("Unexpected file in archive")
        for name, sha in members.items():
            with z.open(name) as f:
                if hashlib.file_digest(f, "sha256").hexdigest() != sha:
                    raise ValueError("Archive contents mismatch")


def data_archive(base, meta, name, names):
    folder = base / "publish"
    folder.mkdir(exist_ok=True)
    path = folder / (name + ".zip.tmp")
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as z:
        for member in names:
            info = zipfile.ZipInfo(member, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 0
            with (base / "payload" / member).open("rb") as src, z.open(info, "w") as dest:
                shutil.copyfileobj(src, dest, 1024 * 1024)
    with path.open("rb") as f:
        sha = hashlib.file_digest(f, "sha256").hexdigest()
    final = folder / ("tongjia-" + name + "-" + sha[:16] + ".zip")
    path.replace(final)
    item = dict(name=name, tag="pending", file=final.name,
                sha256=sha, size=final.stat().st_size,
                files={n: meta["files"][n] for n in names}, group="base")
    check_archive(final, item)
    return item


def data_inventory(base, meta):
    # Legal notices may change without changing hundreds of MB of data.
    # Keep the old notices in the private extraction folder in that case.
    pinned = json.loads(Path(__file__).with_name("online-data.json").read_bytes())
    items = []
    if [p["name"] for p in pinned["packages"]] != list(DATA):
        raise ValueError("Invalid published data packages")
    for pack in pinned["packages"]:
        data, notice = DATA[pack["name"]]
        if set(pack["files"]) != {data, notice}:
            raise ValueError("Invalid published data members")
        if meta["files"][data] != pack["files"][data]:
            break
        item = dict(pack, tag=pinned["tag"], group="base")
        if meta["files"][notice] != pack["files"][notice]:
            item["files"] = {data: pack["files"][data]}
            item["archive_only"] = {notice: pack["files"][notice]}
        verify_entry(item)
        items.append(item)
    else:
        return items

    items = [data_archive(base, meta, name, names) for name, names in DATA.items()]
    revision = hashlib.sha256("".join(p["sha256"] for p in items).encode("ascii")).hexdigest()[:12]
    for item in items:
        item["tag"] = "online-data-" + meta["version"] + "-" + revision
    return items


def inventory(base, meta):
    if meta.get("edition", "full") != "full":
        raise ValueError("Online setup requires the full stage so users can select models")
    items = data_inventory(base, meta)
    models = catalog()
    base_packs = [p for p in models["packages"] if p["name"] in LIBRARIES]
    if sorted(p["name"] for p in base_packs) != sorted(LIBRARIES):
        raise ValueError("Missing or duplicate online models")
    for p in base_packs:
        item = dict(p, tag=models["tag"], group=LIBRARIES[p["name"]])
        verify_entry(item)
        if any(not k.startswith("data/model-licenses/") and meta["files"].get(k) != v
               for k, v in p["files"].items()):
            raise ValueError("CNB model does not match staged payload: " + p["name"])
        items.append(item)
    used = set()
    for item in items:
        if used.intersection(item["files"]):
            raise ValueError("Overlapping online packages")
        used.update(item["files"])
    (base / "online.json").write_text(json.dumps(items, indent=2), "utf8")
    return items


def setup(base, meta, rows, macros, root):
    items = inventory(base, meta)
    keys = {name for entry in items for name in entry["files"]}
    macros.append('#define OnlineSetup')
    macros.append('#define OnlineOrigin "' + ORIGIN + '"')
    steps = []
    for n, entry in enumerate(items):
        filename, sha, size = (entry[k] for k in ("file", "sha256", "size"))
        total = sum((base / "payload" / k).stat().st_size for k in entry["files"] if k in meta["files"])
        # License text files are small. Include a disk space allowance for them.
        total += 65536 * sum(1 for k in entry["files"] if k not in meta["files"])
        # Older archives contain members that are no longer part of the
        # payload. Unpack those ZIPs in Setup's private temp directory and
        # copy only the individually verified files listed in the manifest.
        staging = rf"{{tmp}}\archive-{n}" if entry.get("archive_only") else None
        cond = "" if entry["group"] == "base" else "HasModel('" + entry["group"] + "')"
        row = (f'Source: "{{tmp}}\\{filename}"; DestDir: "{staging or root}"; ExternalSize: {total}; '
               f'Hash: "{sha}"; Flags: external ignoreversion extractarchive recursesubdirs')
        enabled = cond or "True"
        check = f"({cond}) and " if cond else ""
        rows.append(row + f"; Check: {check}not UseExisting({n})")
        steps.extend([f"  if {enabled} then begin", f"    Reusable[{n}] := MayReuse;"])
        for name, digest in sorted(entry["files"].items()):
            rel = name.replace("/", "\\")
            path = base / "payload" / name
            length = path.stat().st_size if path.exists() else 65536
            dest = root if "\\" not in rel else root + "\\" + rel.rsplit("\\", 1)[0]
            if staging:
                rows.append(f'Source: "{staging}\\{rel}"; DestDir: "{dest}"; ExternalSize: {length}; '
                            f'Hash: "{digest}"; Flags: external ignoreversion; '
                            f'Check: {check}not UseExisting({n})')
            rows.append(f'Source: "{{code:PreviousFile|{rel}}}"; DestDir: "{dest}"; DestName: "{Path(name).name}"; '
                        f'ExternalSize: {length}; Hash: "{digest}"; Flags: external ignoreversion; '
                        f'Check: {check}UseExisting({n})')
            steps.append(f"    RequireMember({n}, '{rel}', '{digest}');")
        steps.extend([f"    if Reusable[{n}] then Log('Tongjia reused {filename}')",
                      f"    else AddDownload('{entry['tag']}', '{filename}', '{sha}', {size}, {n});",
                      "  end;"])
    (base / "downloads.iss").write_text("\n".join(steps) + "\n", "utf-8-sig")
    return keys

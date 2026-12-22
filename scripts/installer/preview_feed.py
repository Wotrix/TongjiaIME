"""Write an offline preview of the Windows x64 update feed. Nothing is uploaded."""
import argparse
import json
from pathlib import Path

import package


def preview(stages, base):
    if base.get("product") != "tongjia-ime" or base.get("schema") != 1:
        raise ValueError("Unexpected update feed")
    rows = {}
    for stage in stages:
        meta = json.loads((stage / "release.json").read_bytes())
        version = package.version()[0]
        edition = meta["edition"]
        if edition not in package.EDITIONS or edition in rows or meta["version"] != version:
            raise ValueError("Wrong version or duplicate edition")
        prefix = "Keyboard-" if edition == "keyboard" else ""
        name = f"TongjiaIME-{prefix}Setup-{version}-x64.exe"
        file = stage / name
        if (meta["file"] != name or not file.is_file() or file.is_symlink()
                or not file.stat().st_size or file.stat().st_size != meta["size"]
                or package.digest(file) != meta["sha256"]):
            raise ValueError(f"Invalid installer or digest for {edition}")
        rows[edition] = {key: meta[key] for key in ("version", "edition", "file", "size", "sha256")}

    # Keep the other channel and any edition that was not rebuilt.
    old = [row for row in base["releases"]
           if row["edition"] not in rows or ("-" in row["version"]) != ("-" in version)]
    feed = dict(base, releases=old + list(rows.values()))
    data = json.dumps(feed, indent=2) + "\n"
    if len(data.encode()) > 32768:
        raise ValueError("Feed exceeds the client limit")
    return data


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stages", type=Path, nargs="+", help="directories with release.json and installer")
    args = parser.parse_args()
    source = package.ROOT / "updates/windows-x64.json"
    output = package.OUT / "preview/windows-x64.json"
    result = preview(args.stages, json.loads(source.read_bytes()))
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(result, encoding="utf8")
    print(output)

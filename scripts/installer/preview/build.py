"""Build two UI-only previews. No installation payload is linked into either EXE."""
from pathlib import Path
import os
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
from package import version, build_wizard


def build():
    out = ROOT / "target" / "setup-design"
    out.mkdir(parents=True, exist_ok=True)
    display = version()[0].replace("-beta.", " Beta ").replace("-rc.", " RC ")
    iscc = Path(os.environ["ProgramFiles(x86)"]) / "Inno Setup 6" / "ISCC.exe"
    subprocess.run([iscc, "/Q", "/DAppVer=" + display, "/O" + str(out), HERE / "Native.iss"], check=True)
    build_wizard(out, preview=True)
    print(out)


if __name__ == "__main__":
    build()

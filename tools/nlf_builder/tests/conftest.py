from __future__ import annotations

import sys
from pathlib import Path


BUILDER_DIR = Path(__file__).resolve().parents[1]
if str(BUILDER_DIR) not in sys.path:
    sys.path.insert(0, str(BUILDER_DIR))


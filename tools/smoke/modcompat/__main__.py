"""Entry point for `python tools/smoke/modcompat <command>`."""
from __future__ import annotations

import sys
from pathlib import Path

# Support both `python tools/smoke/modcompat` and `python -m modcompat`.
if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
    from modcompat.cli import main
else:
    from .cli import main

raise SystemExit(main())

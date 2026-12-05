#!/usr/bin/env python3
"""Keep the independently installable Cells skill's handbook in sync."""

import argparse
from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "docs/cells-development.md"
TARGET = ROOT / "skills/cells-development/references/development.md"
HEADER = "<!-- Generated from docs/cells-development.md by scripts/sync-developer-docs.py. Edit the source handbook. -->\n\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true", help="refresh the bundled handbook")
    mode.add_argument("--check", action="store_true", help="check without changing files (default)")
    args = parser.parse_args()
    expected = HEADER + SOURCE.read_text(encoding="utf-8")
    if args.write:
        TARGET.parent.mkdir(parents=True, exist_ok=True)
        TARGET.write_text(expected, encoding="utf-8")
        print("updated skills/cells-development/references/development.md")
        return 0
    if not TARGET.is_file() or TARGET.read_text(encoding="utf-8") != expected:
        print(
            "bundled handbook is out of date; run python3 scripts/sync-developer-docs.py --write",
            file=sys.stderr,
        )
        return 1
    print("developer handbook and bundled skill reference are in sync")
    return 0


if __name__ == "__main__":
    sys.exit(main())

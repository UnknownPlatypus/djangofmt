"""Fail when a version pinned in two config files differs between them."""

from __future__ import annotations

import re
import sys
from pathlib import Path
from typing import Final

ROOT: Final[Path] = Path(__file__).resolve().parent.parent
EDITION: Final[str] = r'^edition = "([^"]+)"$'
PINS: Final[tuple[tuple[str, tuple[str, str], tuple[str, str]], ...]] = (
    ("Rust edition", ("Cargo.toml", EDITION), ("rustfmt.toml", EDITION)),
    (
        "cargo-dist version",
        ("dist-workspace.toml", r'^cargo-dist-version = "([^"]+)"$'),
        ("pyproject.toml", r'"astral-dev-toolchain-cargo-dist==([^"]+)"'),
    ),
)


def pinned(file: str, pattern: str) -> str:
    match = re.search(pattern, (ROOT / file).read_text(), re.MULTILINE)
    if match is None:
        raise SystemExit(f"{file}: no line matches {pattern}")
    return match[1]


def main() -> int:
    exit_code = 0
    for name, (first_file, first), (second_file, second) in PINS:
        first_version = pinned(first_file, first)
        second_version = pinned(second_file, second)
        if first_version != second_version:
            print(
                f"{name}: {first_file} has {first_version}, {second_file} has {second_version}",
                file=sys.stderr,
            )
            exit_code = 1
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())

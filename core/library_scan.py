"""Find folders on this PC that already contain game clips (read-only, time boxed)."""

from __future__ import annotations

import os
import string
import time
from pathlib import Path
from typing import Callable

VIDEO_EXT = {".mp4", ".mkv", ".mov", ".avi", ".webm", ".flv"}
_SKIP = {
    "windows", "program files", "program files (x86)", "programdata", "$recycle.bin",
    "system volume information", "appdata", "node_modules", ".git", "__pycache__",
    "_engine", "smc", "recovery", "perflogs",
}
_MIN_BYTES = 5 * 1024 * 1024  # ignore tiny files (UI sounds, memes, thumbnails)


def _drive_roots() -> list[Path]:
    roots = []
    for letter in string.ascii_uppercase:
        p = Path(f"{letter}:\\")
        try:
            if p.exists():
                roots.append(p)
        except OSError:
            pass
    return roots


def find_clip_folders(
    stop: Callable[[], bool] | None = None,
    on_progress: Callable[[str], None] | None = None,
    time_budget: float = 40.0,
) -> list[dict]:
    """Return [{'path', 'count', 'bytes'}] of folders holding >=1 big video file."""
    t0 = time.monotonic()
    home = Path.home()
    seeds: list[tuple[Path, int]] = []
    for name in ("Videos", "Desktop", "Downloads", "Documents", "Pictures"):
        seeds.append((home / name, 4))
    for r in _drive_roots():
        seeds.append((r, 3))

    found: dict[str, dict] = {}
    visited: set[str] = set()

    def walk(root: Path, depth: int) -> None:
        if depth < 0 or (stop and stop()) or time.monotonic() - t0 > time_budget:
            return
        key = str(root).lower()
        if key in visited:
            return
        visited.add(key)
        count = 0
        total = 0
        subdirs: list[Path] = []
        try:
            with os.scandir(root) as it:
                for e in it:
                    try:
                        if e.is_dir(follow_symlinks=False):
                            if e.name.lower() in _SKIP or e.name.startswith("."):
                                continue
                            subdirs.append(Path(e.path))
                        elif e.is_file(follow_symlinks=False):
                            if os.path.splitext(e.name)[1].lower() in VIDEO_EXT:
                                sz = e.stat().st_size
                                if sz >= _MIN_BYTES:
                                    count += 1
                                    total += sz
                    except OSError:
                        continue
        except OSError:
            return
        if count:
            found[str(root)] = {"path": str(root), "count": count, "bytes": total}
            if on_progress:
                on_progress(str(root))
        for sd in subdirs:
            walk(sd, depth - 1)

    for seed, depth in seeds:
        if seed.exists():
            walk(seed, depth)
        if stop and stop():
            break

    # keep only top-most folders (a parent that already has direct clips hides nothing: both are listed)
    out = sorted(found.values(), key=lambda d: d["bytes"], reverse=True)
    return out[:60]

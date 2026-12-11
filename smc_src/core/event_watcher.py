"""Lightweight watcher for clipvault_events.jsonl and clips directory using os.scandir."""

from __future__ import annotations

import json
import threading
import time
from pathlib import Path
from typing import Callable

from config import EVENT_BRIDGE_FILE
from core.game_detector import clean_game_name
from core.media_engine import _fast_walk_videos, is_video_file_ready


class OBSEventWatcher:
    """Monitors clipvault_events.jsonl and clips_dir with minimal overhead."""

    def __init__(
        self,
        on_event: Callable[[dict], None],
        clips_dir_fn: Callable[[], str] | None = None,
    ) -> None:
        self.on_event = on_event
        self.clips_dir_fn = clips_dir_fn
        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None
        self._lock = threading.Lock()
        self._known_files: set[str] = set()
        self._recent_handled: dict[str, float] = {}

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop_event.clear()
        self._snapshot_existing_files()
        self._thread = threading.Thread(target=self._loop, daemon=True, name="OBSEventWatcher")
        self._thread.start()

    def stop(self) -> None:
        self._stop_event.set()

    def mark_handled(self, file_path: str | Path) -> None:
        """Prevent folder watcher from firing duplicate folder_clip_detected for a clip we already saved/moved."""
        try:
            resolved = str(Path(file_path).resolve())
        except Exception:
            resolved = str(file_path)
        now = time.monotonic()
        with self._lock:
            self._known_files.add(str(file_path))
            self._known_files.add(resolved)
            self._recent_handled[resolved] = now
            self._recent_handled = {k: v for k, v in self._recent_handled.items() if now - v < 25.0}

    def was_recently_handled(self, file_path: str | Path) -> bool:
        try:
            resolved = str(Path(file_path).resolve())
        except Exception:
            resolved = str(file_path)
        now = time.monotonic()
        with self._lock:
            ts = self._recent_handled.get(resolved, 0.0)
            return (now - ts) < 15.0

    def _snapshot_existing_files(self) -> None:
        if not self.clips_dir_fn:
            return
        root = Path(self.clips_dir_fn())
        if not root.exists():
            return
        try:
            ready = {str(p) for p, _ in _fast_walk_videos(root) if is_video_file_ready(p)}
            with self._lock:
                self._known_files = ready
        except Exception:
            with self._lock:
                self._known_files = set()

    def _loop(self) -> None:
        EVENT_BRIDGE_FILE.parent.mkdir(parents=True, exist_ok=True)
        if not EVENT_BRIDGE_FILE.exists():
            EVENT_BRIDGE_FILE.write_text("", encoding="utf-8")

        offset = EVENT_BRIDGE_FILE.stat().st_size
        tick = 0
        while not self._stop_event.is_set():
            try:
                size = EVENT_BRIDGE_FILE.stat().st_size
                if size < offset:
                    offset = 0
                if size > offset:
                    with open(EVENT_BRIDGE_FILE, "r", encoding="utf-8", errors="replace") as f:
                        f.seek(offset)
                        lines = f.readlines()
                        offset = f.tell()
                    for line in lines:
                        line = line.strip()
                        if not line:
                            continue
                        try:
                            data = json.loads(line)
                            self.on_event(data)
                        except json.JSONDecodeError:
                            continue
            except Exception:
                pass

            tick += 1
            if tick % 4 == 0 and self.clips_dir_fn:
                self._check_new_files()

            time.sleep(0.6)

    def _check_new_files(self) -> None:
        root = Path(self.clips_dir_fn())
        if not root.exists():
            return
        try:
            all_walked = _fast_walk_videos(root)
            ready_paths = {str(p) for p, _ in all_walked if is_video_file_ready(p)}
            with self._lock:
                added = ready_paths - self._known_files
                removed = self._known_files - ready_paths
                # Only treat a file as removed if it truly doesn't exist in all_walked anymore
                all_str = {str(p) for p, _ in all_walked}
                truly_removed = {r for r in removed if r not in all_str}
                self._known_files = (self._known_files - truly_removed) | ready_paths

            for fpath in sorted(added):
                if self.was_recently_handled(fpath):
                    continue
                p = Path(fpath)
                rel = p.relative_to(root)
                raw_game = rel.parts[0] if len(rel.parts) > 1 else "General"
                game = clean_game_name(raw_game, p.name)
                self.on_event(
                    {
                        "event": "folder_clip_detected",
                        "path": str(p),
                        "game": game,
                        "timestamp": int(time.time()),
                    }
                )
            if truly_removed and not added:
                self.on_event({"event": "folder_clip_removed"})
        except Exception:
            pass

"""Entry point for ClipVault Overlay with --minimized startup support and crash logging."""

from __future__ import annotations

import ctypes
import sys
import threading
import traceback

from config import DATA_DIR


def _set_dpi_awareness() -> None:
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(1)
    except Exception:
        try:
            ctypes.windll.user32.SetProcessDPIAware()
        except Exception:
            pass


def _log_exception(exc_type, exc_val, exc_tb) -> None:
    try:
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        with open(DATA_DIR / "crash.log", "a", encoding="utf-8") as f:
            f.write("".join(traceback.format_exception(exc_type, exc_val, exc_tb)) + "\n")
    except Exception:
        pass


def main() -> int:
    sys.excepthook = _log_exception
    threading.excepthook = lambda args: _log_exception(args.exc_type, args.exc_value, args.exc_traceback)
    _set_dpi_awareness()

    start_minimized = "--minimized" in sys.argv or "--tray" in sys.argv
    open_file = ""
    for arg in sys.argv[1:]:
        if not arg.startswith("-"):
            from pathlib import Path

            p = Path(arg)
            if p.is_file():
                open_file = str(p.resolve())
                break

    if open_file:
        from core.win_integration import send_open_clip_ipc

        if send_open_clip_ipc(open_file):
            return 0

    from ui.overlay_app import ClipVaultApp

    app = ClipVaultApp(start_minimized=start_minimized, initial_clip=open_file)
    app.run()
    return 0


if __name__ == "__main__":
    sys.exit(main())

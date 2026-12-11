"""Bundle a minimal, self-contained portable MPC-HC 64-bit engine inside _engine/mpc/."""

from __future__ import annotations

import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_MPC_SRC = Path(r"C:\Program Files (x86)\K-Lite Codec Pack\MPC-HC64")
MPC_ENGINE_DIR = ROOT / "_engine" / "mpc"

PORTABLE_MPC_INI = """[Settings]
UseIni=1
DefaultVideoFrame=4
KeepAspectRatio=1
AutoZoom=0
RememberWindowSize=0
RememberWindowPos=0
RememberFilePos=0
UpdaterAutoCheck=0
AllowMultipleInstances=1
LaunchFullScreen=0
fEnableSubtitles=1
HideWindowedControls=1
ShowOSD=0
UseWin7Taskbar=0
HideCDROMsSubMenu=1
"""


def prepare_mpc_engine(src_dir: Path = DEFAULT_MPC_SRC, dest_dir: Path = MPC_ENGINE_DIR) -> tuple[bool, str]:
    exe_src = src_dir / "mpc-hc64.exe"
    if not exe_src.is_file():
        return False, f"MPC-HC executable not found under {src_dir}"

    if dest_dir.exists():
        shutil.rmtree(dest_dir, ignore_errors=True)
    dest_dir.mkdir(parents=True, exist_ok=True)

    shutil.copy2(exe_src, dest_dir / "mpc-hc64.exe")

    for sub in ("LAVFilters64", "MPCVR", "Shaders", "Shaders11"):
        sp = src_dir / sub
        if sp.is_dir():
            shutil.copytree(
                sp,
                dest_dir / sub,
                ignore=shutil.ignore_patterns("*.pdb", "*.txt"),
                dirs_exist_ok=True,
            )

    (dest_dir / "mpc-hc64.ini").write_text(PORTABLE_MPC_INI, encoding="utf-8")

    total_bytes = sum(f.stat().st_size for f in dest_dir.rglob("*") if f.is_file())
    return True, f"Prepared portable MPC-HC engine at {dest_dir} ({total_bytes / 1048576:.1f} MB)"


if __name__ == "__main__":
    src = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_MPC_SRC
    ok, msg = prepare_mpc_engine(src)
    print(msg)
    raise SystemExit(0 if ok else 1)

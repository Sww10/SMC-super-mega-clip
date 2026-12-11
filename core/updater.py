"""In-app Update Checker and seamless ZIP / Installer Updater preserving user data and engines."""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path
from typing import Callable

from config import APP_DIR, APP_VERSION


def _parse_ver(v: str) -> tuple[int, ...]:
    nums = []
    for part in str(v or "0").lstrip("vV").split("."):
        digits = "".join(ch for ch in part if ch.isdigit())
        nums.append(int(digits) if digits else 0)
    return tuple(nums or [0])


def is_newer_version(remote_ver: str, current_ver: str = APP_VERSION) -> bool:
    return _parse_ver(remote_ver) > _parse_ver(current_ver)


def check_for_updates(manifest_url: str, timeout: float = 5.0) -> dict | None:
    """Fetch JSON manifest {'version': '2.2.0', 'notes': '...', 'zip_url': '...', 'installer_url': '...'}."""
    url = (manifest_url or "").strip()
    if not url:
        return None
    try:
        req = urllib.request.Request(url, headers={"User-Agent": f"SMC/{APP_VERSION}"})
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        remote_v = str(data.get("version", "")).strip()
        if remote_v and is_newer_version(remote_v, APP_VERSION):
            return {
                "version": remote_v,
                "notes": str(data.get("notes", "")),
                "zip_url": str(data.get("zip_url", "")),
                "installer_url": str(data.get("installer_url", "")),
            }
    except Exception:
        pass
    return None


def _download_file(url: str, dest: Path, on_progress: Callable[[float], None] | None = None) -> None:
    req = urllib.request.Request(url, headers={"User-Agent": f"SMC/{APP_VERSION}"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        total = int(resp.headers.get("Content-Length") or 0)
        done = 0
        with open(dest, "wb") as f:
            while True:
                chunk = resp.read(65536)
                if not chunk:
                    break
                f.write(chunk)
                done += len(chunk)
                if on_progress and total > 0:
                    on_progress(min(1.0, done / total))


def apply_update_package(
    source_url_or_path: str,
    on_progress: Callable[[float], None] | None = None,
) -> tuple[bool, str]:
    """Download or open an update ZIP / Setup EXE and schedule seamless restart-replace."""
    src = (source_url_or_path or "").strip()
    if not src:
        return False, "No update URL or file specified."

    stage_dir = Path(tempfile.mkdtemp(prefix="smc_upd_"))
    try:
        if src.lower().startswith(("http://", "https://")):
            fname = "update_pkg.exe" if src.lower().split("?")[0].endswith(".exe") else "update_pkg.zip"
            pkg_path = stage_dir / fname
            _download_file(src, pkg_path, on_progress=on_progress)
        else:
            p = Path(src)
            if not p.is_file():
                return False, f"Update file not found: {src}"
            pkg_path = p

        # Silent EXE Installer update
        if pkg_path.suffix.lower() == ".exe":
            subprocess.Popen(
                [
                    str(pkg_path),
                    "/VERYSILENT",
                    "/SUPPRESSMSGBOXES",
                    "/NORESTART",
                    "/CLOSEAPPLICATIONS",
                    "/FORCECLOSEAPPLICATIONS",
                ],
                creationflags=subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP,
            )
            return True, "Launching silent update installer..."

        # ZIP Package update (preserves user data/, .cache/, and _engine/)
        if pkg_path.suffix.lower() == ".zip":
            extract_dir = stage_dir / "extracted"
            with zipfile.ZipFile(pkg_path, "r") as zf:
                zf.extractall(extract_dir)

            # Support both root-level zip or single nested SMC/ / ClipVault/ folder inside zip
            children = [c for c in extract_dir.iterdir() if c.name != "__MACOSX"]
            payload_dir = (
                children[0]
                if (
                    len(children) == 1
                    and children[0].is_dir()
                    and (
                        (children[0] / "main.py").is_file()
                        or (children[0] / "SMC.exe").is_file()
                        or (children[0] / "ClipVault.exe").is_file()
                    )
                )
                else extract_dir
            )

            if getattr(sys, "frozen", False):
                relaunch = f'"{Path(sys.executable).resolve()}"'
            else:
                pyw = Path(sys.executable).with_name("pythonw.exe")
                interp = pyw if pyw.is_file() else Path(sys.executable)
                relaunch = f'"{interp}" "{APP_DIR / "main.py"}"'

            bat_path = stage_dir / "apply_update.bat"
            bat = (
                "@echo off\r\n"
                "timeout /t 2 /nobreak >nul\r\n"
                f'robocopy "{payload_dir}" "{APP_DIR}" /E /XD data .cache _engine /XF *.log >nul\r\n'
                f'if exist "{payload_dir}\\_engine\\obs\\obs-plugins" robocopy "{payload_dir}\\_engine\\obs\\obs-plugins" "{APP_DIR}\\_engine\\obs\\obs-plugins" /E >nul\r\n'
                f"start \"\" {relaunch}\r\n"
                f'rmdir /s /q "{stage_dir}" >nul 2>&1\r\n'
            )
            bat_path.write_text(bat, encoding="utf-8")
            subprocess.Popen(
                ["cmd", "/c", str(bat_path)],
                creationflags=subprocess.CREATE_NO_WINDOW | subprocess.DETACHED_PROCESS,
            )
            return True, "Applying update & restarting SMC..."

        return False, "Unsupported update format (use .zip or .exe)."
    except Exception as exc:
        shutil.rmtree(stage_dir, ignore_errors=True)
        return False, f"Update error: {exc}"

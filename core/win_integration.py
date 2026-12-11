"""Windows Explorer Context Menu, Open-With / Default Video ProgID registration, and single-instance IPC."""

from __future__ import annotations

import json
import os
import socket
import sys
import threading
from pathlib import Path
from typing import Callable

from config import APP_DIR

VIDEO_EXTS = (".mp4", ".mkv", ".mov", ".avi", ".flv", ".ts", ".webm")
_IPC_PORT = 47891
_PROGID = "SMC.VideoFile"
_ICON_FILE = APP_DIR / "assets" / "smc.ico"


def _launch_command_template() -> tuple[str, str]:
    """Return (command_with_%1, exe_basename) for Windows shell association."""
    if getattr(sys, "frozen", False):
        exe = str(Path(sys.executable).resolve())
        return f'"{exe}" "%1"', Path(exe).name
    pyw = Path(sys.executable).with_name("pythonw.exe")
    interp = pyw if pyw.is_file() else Path(sys.executable)
    main_py = APP_DIR / "main.py"
    return f'"{interp}" "{main_py}" "%1"', interp.name


def _icon_path_str() -> str:
    if _ICON_FILE.is_file():
        return str(_ICON_FILE)
    if getattr(sys, "frozen", False):
        return f"{Path(sys.executable).resolve()},0"
    return f"{sys.executable},0"


def register_explorer_open_with() -> tuple[bool, str]:
    """Register HKCU right-click 'Play Fullscreen in ClipVault' & 'Open With -> Always' support."""
    try:
        import winreg

        cmd, exe_name = _launch_command_template()
        icon_val = _icon_path_str()

        # 1. ProgID SMC.VideoFile (appears in Windows Open With & Always Use list)
        prog_base = rf"Software\Classes\{_PROGID}"
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, prog_base) as k:
            winreg.SetValueEx(k, "", 0, winreg.REG_SZ, "SMC Video Clip")
            winreg.SetValueEx(k, "FriendlyTypeName", 0, winreg.REG_SZ, "SMC Video")
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, rf"{prog_base}\DefaultIcon") as k:
            winreg.SetValueEx(k, "", 0, winreg.REG_SZ, icon_val)
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, rf"{prog_base}\shell\open") as k:
            winreg.SetValueEx(k, "", 0, winreg.REG_SZ, "▶ Play Fullscreen in SMC")
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, rf"{prog_base}\shell\open\command") as k:
            winreg.SetValueEx(k, "", 0, winreg.REG_SZ, cmd)

        # 2. Applications registration
        app_base = rf"Software\Classes\Applications\{exe_name}"
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, app_base) as k:
            winreg.SetValueEx(k, "FriendlyAppName", 0, winreg.REG_SZ, "SMC")
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, rf"{app_base}\shell\open\command") as k:
            winreg.SetValueEx(k, "", 0, winreg.REG_SZ, cmd)
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, rf"{app_base}\SupportedTypes") as k:
            for ext in VIDEO_EXTS:
                winreg.SetValueEx(k, ext, 0, winreg.REG_SZ, "")

        # 3. Direct Right-Click context menu entry + OpenWithProgids for every video extension
        for ext in VIDEO_EXTS:
            shell_key = rf"Software\Classes\SystemFileAssociations\{ext}\shell\SMCPlay"
            with winreg.CreateKey(winreg.HKEY_CURRENT_USER, shell_key) as k:
                winreg.SetValueEx(k, "", 0, winreg.REG_SZ, "▶ Play Fullscreen in SMC")
                winreg.SetValueEx(k, "Icon", 0, winreg.REG_SZ, icon_val)
            with winreg.CreateKey(winreg.HKEY_CURRENT_USER, rf"{shell_key}\command") as k:
                winreg.SetValueEx(k, "", 0, winreg.REG_SZ, cmd)
            with winreg.CreateKey(
                winreg.HKEY_CURRENT_USER, rf"Software\Classes\{ext}\OpenWithProgids"
            ) as k:
                winreg.SetValueEx(k, _PROGID, 0, winreg.REG_NONE, b"")

        return True, "Added 'Play Fullscreen in SMC' to right-click & Open With ✓"
    except Exception as exc:
        return False, f"Shell registration error: {exc}"


def unregister_explorer_open_with() -> tuple[bool, str]:
    try:
        import winreg

        def _del_tree(root, subkey):
            try:
                with winreg.OpenKey(root, subkey, 0, winreg.KEY_READ | winreg.KEY_WRITE) as k:
                    while True:
                        try:
                            child = winreg.EnumKey(k, 0)
                            _del_tree(root, rf"{subkey}\{child}")
                        except OSError:
                            break
                winreg.DeleteKey(root, subkey)
            except FileNotFoundError:
                pass

        for pid in (_PROGID, "ClipVault.VideoFile"):
            _del_tree(winreg.HKEY_CURRENT_USER, rf"Software\Classes\{pid}")
        for ext in VIDEO_EXTS:
            for skey in ("SMCPlay", "ClipVaultPlay"):
                _del_tree(
                    winreg.HKEY_CURRENT_USER,
                    rf"Software\Classes\SystemFileAssociations\{ext}\shell\{skey}",
                )
            try:
                with winreg.OpenKey(
                    winreg.HKEY_CURRENT_USER,
                    rf"Software\Classes\{ext}\OpenWithProgids",
                    0,
                    winreg.KEY_SET_VALUE,
                ) as k:
                    for pid in (_PROGID, "ClipVault.VideoFile"):
                        try:
                            winreg.DeleteValue(k, pid)
                        except FileNotFoundError:
                            pass
            except FileNotFoundError:
                pass
        return True, "Removed Windows Explorer context menu entries."
    except Exception as exc:
        return False, str(exc)


def is_explorer_open_with_registered() -> bool:
    try:
        import winreg

        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            r"Software\Classes\SystemFileAssociations\.mp4\shell\SMCPlay\command",
            0,
            winreg.KEY_READ,
        ) as k:
            val, _ = winreg.QueryValueEx(k, "")
            return bool(val)
    except Exception:
        return False


def register_default_app_capabilities() -> tuple[bool, str]:
    """Make SMC appear in Windows 'Default apps' so the user can pick it for .mp4/.mkv."""
    try:
        import winreg

        cmd, _exe = _launch_command_template()
        cap = r"Software\SMC\Capabilities"
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, cap) as k:
            winreg.SetValueEx(k, "ApplicationName", 0, winreg.REG_SZ, "SMC")
            winreg.SetValueEx(k, "ApplicationDescription", 0, winreg.REG_SZ, "SMC game clip player and recorder")
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, rf"{cap}\FileAssociations") as k:
            for ext in VIDEO_EXTS:
                winreg.SetValueEx(k, ext, 0, winreg.REG_SZ, _PROGID)
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, r"Software\RegisteredApplications") as k:
            winreg.SetValueEx(k, "SMC", 0, winreg.REG_SZ, cap)
        return True, "SMC can now be chosen as the default video app."
    except Exception as exc:
        return False, str(exc)


def open_windows_default_apps_settings() -> None:
    try:
        os.startfile("ms-settings:defaultapps")
    except Exception:
        pass


def send_open_clip_ipc(clip_path: str) -> bool:
    """Forward a clip path to an already-running ClipVault instance so it opens in Fullscreen."""
    try:
        with socket.create_connection(("127.0.0.1", _IPC_PORT), timeout=0.4) as s:
            payload = json.dumps({"open_clip": str(Path(clip_path).resolve())}, ensure_ascii=False)
            s.sendall((payload + "\n").encode("utf-8"))
            resp = s.recv(64)
            return resp.startswith(b"OK")
    except Exception:
        return False


def start_open_clip_listener(on_open_clip: Callable[[str], None]) -> socket.socket | None:
    """Listen on loopback for Windows Explorer 'Open with ClipVault' commands."""
    try:
        srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        srv.bind(("127.0.0.1", _IPC_PORT))
        srv.listen(4)
        srv.settimeout(0.6)
    except Exception:
        return None

    def _accept_loop() -> None:
        while True:
            try:
                conn, _addr = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            try:
                with conn:
                    raw = conn.recv(4096).decode("utf-8", errors="ignore").strip()
                    if raw:
                        data = json.loads(raw.splitlines()[0])
                        cp = data.get("open_clip", "")
                        if cp and Path(cp).is_file():
                            conn.sendall(b"OK\n")
                            on_open_clip(cp)
                        else:
                            conn.sendall(b"ERR\n")
            except Exception:
                pass

    threading.Thread(target=_accept_loop, daemon=True, name="ClipOpenIPC").start()
    return srv


def send_to_recycle_bin(path) -> bool:
    """Move a file to the Windows Recycle Bin (undo-able). Returns True on success."""
    import ctypes
    from ctypes import wintypes

    class SHFILEOPSTRUCTW(ctypes.Structure):
        _fields_ = [
            ("hwnd", wintypes.HWND),
            ("wFunc", wintypes.UINT),
            ("pFrom", wintypes.LPCWSTR),
            ("pTo", wintypes.LPCWSTR),
            ("fFlags", ctypes.c_ushort),
            ("fAnyOperationsAborted", wintypes.BOOL),
            ("hNameMappings", ctypes.c_void_p),
            ("lpszProgressTitle", wintypes.LPCWSTR),
        ]

    FO_DELETE = 3
    FOF_SILENT, FOF_NOCONFIRMATION, FOF_ALLOWUNDO, FOF_NOERRORUI = 0x4, 0x10, 0x40, 0x400
    try:
        op = SHFILEOPSTRUCTW()
        op.hwnd = None
        op.wFunc = FO_DELETE
        op.pFrom = str(path) + "\0"  # double-NUL terminated (ctypes adds the second)
        op.pTo = None
        op.fFlags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI
        rc = ctypes.windll.shell32.SHFileOperationW(ctypes.byref(op))
        from pathlib import Path as _P

        return rc == 0 and not op.fAnyOperationsAborted and not _P(path).exists()
    except Exception:
        return False


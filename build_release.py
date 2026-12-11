"""Build standalone SMC.exe, single-file SMC_Setup.exe (Inno Setup), Release ZIP, and version.json."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

from PIL import Image, ImageDraw

from config import APP_VERSION, GITHUB_REPO

ROOT = Path(__file__).resolve().parent
DIST_DIR = ROOT / "dist"
RELEASE_DIR = DIST_DIR / "SMC"
ICON_PATH = ROOT / "assets" / "smc.ico"
ISS_PATH = ROOT / "installer.iss"
VER_INFO_PATH = ROOT / "smc_version_info.txt"

BUNDLE_SIDE_FILES = [
    "notification_sound.wav",
    "notification_sound_silent.wav",
    "data/gdrive_client.json",
]

EXCLUDED_HEAVY_MODULES = [
    "torch",
    "torchvision",
    "torchaudio",
    "ultralytics",
    "onnx",
    "onnxruntime",
    "matplotlib",
    "scipy",
    "sympy",
    "polars",
    "fitz",
    "pypdf",
    "reportlab",
    "xhtml2pdf",
    "discord",
    "bettercam",
    "mss",
]


def ensure_icon() -> Path:
    ICON_PATH.parent.mkdir(parents=True, exist_ok=True)
    img = Image.new("RGBA", (256, 256), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle(
        [12, 12, 244, 244], radius=52, fill=(33, 33, 33, 255), outline=(118, 185, 0, 255), width=10
    )
    draw.rounded_rectangle([32, 32, 224, 224], radius=38, fill=(118, 185, 0, 255))
    draw.polygon([(94, 72), (186, 128), (94, 184)], fill=(18, 24, 10, 255))
    img.save(
        ICON_PATH,
        format="ICO",
        sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    return ICON_PATH


def find_iscc() -> Path | None:
    candidates = [
        Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / "Inno Setup 6" / "ISCC.exe",
        Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "Inno Setup 6" / "ISCC.exe",
        Path(os.environ.get("LOCALAPPDATA", "")) / "Programs" / "Inno Setup 6" / "ISCC.exe",
    ]
    for p in candidates:
        if p.is_file():
            return p
    return None


def write_inno_script() -> None:
    run_val = '""{app}\\SMC.exe"" --minimized'
    iss = f"""[Setup]
AppName=SMC
AppVersion={APP_VERSION}
AppPublisher=SMC - Super Mega Clip
DefaultDirName={{localappdata}}\\Programs\\SMC
DefaultGroupName=SMC
PrivilegesRequired=lowest
OutputDir={DIST_DIR}
OutputBaseFilename=SMC_Setup
SetupIconFile={ICON_PATH}
Compression=lzma2/fast
SolidCompression=no
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional icons:"
Name: "startup"; Description: "Start SMC automatically with Windows (quietly in tray)"; GroupDescription: "Startup:"

[Files]
Source: "{RELEASE_DIR}\\*"; DestDir: "{{app}}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{{group}}\\SMC"; Filename: "{{app}}\\SMC.exe"
Name: "{{autodesktop}}\\SMC"; Filename: "{{app}}\\SMC.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Run"; ValueType: string; ValueName: "SMCOverlay"; ValueData: "{run_val}"; Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{{app}}\\SMC.exe"; Description: "Launch SMC now"; Flags: nowait postinstall skipifsilent
"""
    ISS_PATH.write_text(iss, encoding="utf-8")


def write_version_info() -> Path:
    parts = [int(x) if x.isdigit() else 0 for x in APP_VERSION.split(".")]
    while len(parts) < 4:
        parts.append(0)
    v_tuple = f"({parts[0]}, {parts[1]}, {parts[2]}, {parts[3]})"
    v_str = ".".join(str(x) for x in parts[:4])
    content = f"""VSVersionInfo(
  ffi=FixedFileInfo(
    filevers={v_tuple},
    prodvers={v_tuple},
    mask=0x3f,
    flags=0x0,
    OS=0x40004,
    fileType=0x1,
    subtype=0x0,
    date=(0, 0)
  ),
  kids=[
    StringFileInfo([
      StringTable(
        '040904B0',
        [
          StringStruct('CompanyName', 'SMC - Super Mega Clip'),
          StringStruct('FileDescription', 'SMC Game Clipper & Studio'),
          StringStruct('FileVersion', '{v_str}'),
          StringStruct('InternalName', 'SMC'),
          StringStruct('OriginalFilename', 'SMC.exe'),
          StringStruct('ProductName', 'SMC - Super Mega Clip'),
          StringStruct('ProductVersion', '{v_str}')
        ]
      )
    ]),
    VarFileInfo([VarStruct('Translation', [1033, 1200])])
  ]
)
"""
    VER_INFO_PATH.write_text(content, encoding="utf-8")
    return VER_INFO_PATH


def main() -> int:
    icon = ensure_icon()
    ver_info = write_version_info()
    print(f"Icon ready: {icon}")
    print("Building standalone SMC.exe with PyInstaller...")

    cmd = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        "--windowed",
        "--name",
        "SMC",
        "--icon",
        str(icon),
        "--version-file",
        str(ver_info),
        "--add-data",
        f"{ROOT / 'notification_sound.wav'};.",
        "--add-data",
        f"{ROOT / 'notification_sound_silent.wav'};.",
        "--add-data",
        f"{ROOT / 'obs_scripts' / 'obs_clipvault_bridge.lua'};obs_scripts",
        "--collect-all",
        "customtkinter",
        "--collect-all",
        "imageio_ffmpeg",
        "--collect-all",
        "pycaw",
        "--hidden-import",
        "pystray._win32",
        "--hidden-import",
        "pynvml",
        "--hidden-import",
        "requests",
    ]
    for mod in EXCLUDED_HEAVY_MODULES:
        cmd.extend(["--exclude-module", mod])
    cmd.append(str(ROOT / "main.py"))

    proc = subprocess.run(cmd, cwd=str(ROOT))
    if proc.returncode != 0:
        print("PyInstaller failed.")
        return proc.returncode

    for fname in BUNDLE_SIDE_FILES:
        src = ROOT / fname
        if src.is_file():
            dest = RELEASE_DIR / fname
            dest.parent.mkdir(parents=True, exist_ok=True)
            print(f"Copying {fname} into {dest}...")
            shutil.copy2(src, dest)

    eng_src = ROOT / "_engine"
    if eng_src.is_dir():
        eng_dest = RELEASE_DIR / "_engine"
        print(f"Copying embedded OBS & MPC engines into {eng_dest}...")
        if eng_dest.exists():
            shutil.rmtree(eng_dest, ignore_errors=True)
        shutil.copytree(eng_src, eng_dest, ignore=shutil.ignore_patterns("*.pdb", "config", "logs"))
        # Also ship the audio plugin outside _engine: in-app updates skip _engine/, and the app
        # copies it into place on start (core/audio_engine.py::_install_from_payload).
        _dll = eng_src / "obs" / "obs-plugins" / "64bit" / "smc-audio-sources.dll"
        if _dll.is_file():
            _pl = RELEASE_DIR / "native_payload"
            _pl.mkdir(parents=True, exist_ok=True)
            shutil.copy2(_dll, _pl / _dll.name)
        else:
            print("WARNING: smc-audio-sources.dll NOT found in _engine/obs/obs-plugins/64bit - "
                  "this release will record with the legacy audio capture!")

    iscc = find_iscc()
    if iscc:
        write_inno_script()
        print(f"Compiling single-file installer with {iscc}...")
        r = subprocess.run([str(iscc), str(ISS_PATH)], cwd=str(ROOT))
        if r.returncode == 0:
            print(f"Installer EXE: {DIST_DIR / 'SMC_Setup.exe'}")
        else:
            print("Inno Setup failed.")
            return r.returncode
    else:
        print("ISCC.exe not found; skipping Setup.exe creation.")

    print("Creating shareable SMC_Release.zip & version.json update manifest...")
    zip_path = shutil.make_archive(str(DIST_DIR / "SMC_Release"), "zip", str(DIST_DIR), "SMC")
    manifest = {
        "version": APP_VERSION,
        "notes": f"SMC - Super Mega Clip v{APP_VERSION}",
        "zip_url": f"https://github.com/{GITHUB_REPO}/releases/latest/download/SMC_Release.zip",
        "installer_url": f"https://github.com/{GITHUB_REPO}/releases/latest/download/SMC_Setup.exe",
    }
    manifest_txt = json.dumps(manifest, indent=2)
    (DIST_DIR / "version.json").write_text(manifest_txt, encoding="utf-8")
    (ROOT / "version.json").write_text(manifest_txt, encoding="utf-8")
    print(f"Release folder: {RELEASE_DIR}")
    print(f"Shareable ZIP : {zip_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

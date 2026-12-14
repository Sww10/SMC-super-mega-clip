"""Build the installer of SMC v3.

    python packaging/release.py            a beta, installed beside the normal SMC
    python packaging/release.py --final    replaces the Python version

Result in C:/smc_build/release/<version>/: SMC_Setup.exe and version.json. Nothing is uploaded.

Reports of users go to the Discord webhook in C:/smc_build/reports.txt (one line, kept out of the
repository because whoever has it can post there). Without that file SMC opens GitHub instead.

With the server of SMC (../cloud) its address stands in C:/smc_build/cloud.txt. Then the program does not know the
webhook at all: the server sends the cards.

Needs Rust, Inno Setup 6, the engine in ../_engine/obs, and the shared GPL build of FFmpeg from
github.com/BtbN/FFmpeg-Builds unpacked below C:/smc_build/deps/ffmpeg.
"""

import glob
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

RUST = Path(__file__).resolve().parent.parent
REPO = RUST.parent
BUILD = Path("C:/smc_build")
ENGINE = REPO / "_engine" / "obs"
GITHUB = "https://github.com/Sww10/SMC-super-mega-clip/releases/latest/download"
# 300 MB that SMC never uses. OBS does not start without it (nor without any other folder of `core`),
# so an empty one takes its place.
BROWSER = "obs-browser"
FFMPEG = ["ffmpeg.exe", "ffprobe.exe", "avcodec-*.dll", "avdevice-*.dll", "avfilter-*.dll", "avformat-*.dll",
          "avutil-*.dll", "swresample-*.dll", "swscale-*.dll"]
RUNTIME = ["msvcp140.dll", "msvcp140_1.dll", "msvcp140_2.dll", "vcruntime140.dll", "vcruntime140_1.dll"]
NOTES = """SMC itself is free software: GPL-3.0, see LICENSE.txt.

It uses these programs. Each runs on its own and has its own license:

OBS Studio    GPL-2.0    _engine/obs/LICENSE_OBS_GPLv2.txt   https://github.com/obsproject/obs-studio
FFmpeg        GPL-3.0    ffmpeg/LICENSE.txt                  https://github.com/BtbN/FFmpeg-Builds
Slint         GPL-3.0                                        https://slint.dev

The audio plugin for OBS (smc-audio-sources.dll) is part of SMC:
https://github.com/Sww10/SMC-super-mega-clip/tree/main/native/plugin
"""


def stop(text):
    sys.exit("STOP: " + text)


def reports():
    """The address of feedback.rs, scrambled."""
    file = BUILD / "reports.txt"
    address = file.read_text(encoding="utf-8-sig").strip() if file.is_file() else ""
    if address and not re.fullmatch(r"https://discord(app)?\.com/api/webhooks/\d+/[\w-]{20,}", address):
        stop("C:/smc_build/reports.txt has no Discord webhook in it")
    print("Reports go to", "Discord" if address else "GitHub (no C:/smc_build/reports.txt)")
    key = b"super mega clip"
    return bytes(b ^ key[i % len(key)] for i, b in enumerate(address.encode())).hex()


def cloud():
    file = BUILD / "cloud.txt"
    address = file.read_text(encoding="utf-8-sig").strip().rstrip("/") if file.is_file() else ""
    if address and not re.fullmatch(r"https://[\w.-]+", address):
        stop("C:/smc_build/cloud.txt has no https address in it")
    print("Server:", address or "none (no C:/smc_build/cloud.txt)")
    return address


def linker(path):
    """Version of the C++ tools a program was made with, e.g. (14, 51)."""
    d = Path(path).read_bytes()[:4096]
    at = struct.unpack_from("<I", d, 0x3C)[0]
    return d[at + 26], d[at + 27]


def build():
    target = BUILD / "release-target"
    home = Path.home()
    cut = [(RUST, "smc"), (REPO, "smc"), (Path(os.environ.get("CARGO_HOME", home / ".cargo")), "cargo"),
           (Path(os.environ.get("RUSTUP_HOME", home / ".rustup")), "rustup"), (home, "home")]
    # The last match counts, so the longest paths come last.
    cut.sort(key=lambda c: len(str(c[0])))
    flags = ["-C", "target-feature=+crt-static"]
    for path, name in cut:
        flags.append(f"--remap-path-prefix={path}={name}")
    env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags), "CARGO_TARGET_DIR": str(target),
           "SMC_DEV_ENGINE": "", "SMC_CLOUD": cloud()}
    env["SMC_REPORTS"] = "" if env["SMC_CLOUD"] else reports()
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "smc-ui"], cwd=RUST, env=env, check=True)
    exe = target / "release" / "smc.exe"
    data = exe.read_bytes().lower()
    for enc in ("utf-8", "utf-16-le"):
        if home.name.lower().encode(enc) in data:
            stop(f"the program contains the name of this Windows user ({home.name})")
    return exe


def stage(exe, to):
    if to.exists():
        shutil.rmtree(to)
    to.mkdir(parents=True)
    shutil.copy2(exe, to / "SMC.exe")
    (to / "THIRD_PARTY.txt").write_text(NOTES, encoding="utf-8")
    shutil.copy2(REPO / "LICENSE", to / "LICENSE.txt")

    obs = to / "_engine" / "obs"
    skip = lambda _, names: [n for n in names if n in (BROWSER, "config", "logs") or n.lower().endswith(".pdb")]
    shutil.copytree(ENGINE, obs, ignore=skip)
    if not (obs / "obs-plugins/64bit/smc-audio-sources.dll").is_file():
        stop("the audio plugin is missing in _engine/obs/obs-plugins/64bit")

    stub = obs / "core" / BROWSER / f"{BROWSER}.dll"
    stub.parent.mkdir()
    subprocess.run(["rustc", "--crate-name", "obs_browser", "--crate-type", "cdylib", "-O", "-C", "panic=abort", "-C", "strip=symbols",
                    "-C", "target-feature=+crt-static", "-o", str(stub), str(RUST / "packaging/obs_browser_stub.rs")], check=True)
    for extra in stub.parent.iterdir():
        if extra != stub:
            extra.unlink()

    # OBS needs the Visual C++ runtime, which a fresh Windows does not have.
    runtime = Path(os.environ["SystemRoot"]) / "System32"
    have = linker(runtime / "msvcp140.dll")
    need = max(linker(p) for p in glob.glob(str(obs / "**/*.dll"), recursive=True) + glob.glob(str(obs / "**/*.exe"), recursive=True))
    if need[0] == 14 and have < need:
        stop(f"the Visual C++ runtime of this PC {have} is older than what OBS needs {need}")
    for name in RUNTIME:
        shutil.copy2(runtime / name, obs / "bin/64bit" / name)

    found = glob.glob(str(BUILD / "deps/ffmpeg/**/bin/ffprobe.exe"), recursive=True)
    if len(found) != 1:
        stop("exactly one FFmpeg build is expected below C:/smc_build/deps/ffmpeg")
    bin_dir = Path(found[0]).parent
    (to / "ffmpeg").mkdir()
    for pattern in FFMPEG:
        for f in bin_dir.glob(pattern):
            shutil.copy2(f, to / "ffmpeg" / f.name)
    shutil.copy2(bin_dir.parent / "LICENSE.txt", to / "ffmpeg" / "LICENSE.txt")


def installer(to, out, version, final):
    places = [os.environ.get("LOCALAPPDATA", "") + "/Programs", os.environ.get("ProgramFiles(x86)", ""), os.environ.get("ProgramFiles", "")]
    iscc = next((p for p in (Path(x) / "Inno Setup 6/ISCC.exe" for x in places) if p.is_file()), None)
    if iscc is None:
        stop("Inno Setup 6 is not installed")
    number = version.split("-")[0] + ".0"
    defines = [f"/DVersion={version}", f"/DNumber={number}", f"/DStage={to}", f"/DOut={out}", f"/DIcon={REPO / 'assets/smc.ico'}"]
    if not final:
        defines.append("/DBeta")
    subprocess.run([str(iscc), "/Qp", *defines, str(RUST / "packaging/smc.iss")], check=True)
    return out / "SMC_Setup.exe"


def main():
    final = "--final" in sys.argv[1:]
    version = re.search(r'^version = "(.+?)"', (RUST / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
    if final and "-" in version:
        stop(f"{version} is a beta; change the version in Cargo.toml first")
    out = BUILD / "release" / version
    out.mkdir(parents=True, exist_ok=True)
    folder = out / "SMC"
    stage(build(), folder)
    setup = installer(folder, out, version, final)
    manifest = {
        "version": version,
        "notes": f"SMC - Super Mega Clip v{version}",
        # Empty, so that the Python version takes the installer: only that removes it properly.
        "zip_url": "",
        "installer_url": f"{GITHUB}/SMC_Setup.exe",
        "installer_sha256": hashlib.sha256(setup.read_bytes()).hexdigest(),
    }
    (out / "version.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    size = sum(f.stat().st_size for f in folder.rglob("*") if f.is_file())
    print(f"{setup}: {setup.stat().st_size / 1e6:.0f} MB, installed {size / 1e6:.0f} MB")


if __name__ == "__main__":
    main()

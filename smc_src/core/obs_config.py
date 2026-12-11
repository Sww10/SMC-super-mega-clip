"""OBS Studio profile reader/writer, PC hardware advisor, and quality/replay-time presets."""

from __future__ import annotations

import configparser
import json
import os
from dataclasses import dataclass
from pathlib import Path

import psutil

_ACTIVE_OBS_MODE = "embedded"


def set_active_obs_mode(mode: str) -> None:
    global _ACTIVE_OBS_MODE
    _ACTIVE_OBS_MODE = mode if mode in ("embedded", "external") else "embedded"


@dataclass
class PCProfile:
    gpu_name: str
    vram_gb: float
    ram_gb: float
    cpu_cores: int
    recommended_preset: str
    advice_text: str


@dataclass
class QualityPreset:
    key: str
    label: str
    description: str
    width: int
    height: int
    fps: int
    encoder: str  # "obs_nvenc_h264_tex" | "obs_x264"
    cqp: int
    bitrate_kbps: int


QUALITY_PRESETS: dict[str, QualityPreset] = {
    "low": QualityPreset(
        key="low",
        label="Low / Potato PC (720p 30fps)",
        description="Lightest CPU/GPU load and small file sizes. Best for older PCs or laptops.",
        width=1280,
        height=720,
        fps=30,
        encoder="obs_x264",
        cqp=25,
        bitrate_kbps=4000,
    ),
    "balanced": QualityPreset(
        key="balanced",
        label="Balanced (1080p 60fps)",
        description="Sharp 1080p60 gameplay with low performance impact and reasonable file size.",
        width=1920,
        height=1080,
        fps=60,
        encoder="obs_nvenc_h264_tex",
        cqp=22,
        bitrate_kbps=12000,
    ),
    "high": QualityPreset(
        key="high",
        label="High (1080p 60fps Crisp)",
        description="High-clarity CQP 18 recording for fast-paced shooters and content creation.",
        width=1920,
        height=1080,
        fps=60,
        encoder="obs_nvenc_h264_tex",
        cqp=18,
        bitrate_kbps=20000,
    ),
    "ultra": QualityPreset(
        key="ultra",
        label="Ultra (1440p 60fps Master)",
        description="Full 1440p60 CQP 16 quality for RTX 3070/4070+ and high-end systems.",
        width=2560,
        height=1440,
        fps=60,
        encoder="obs_nvenc_h264_tex",
        cqp=16,
        bitrate_kbps=35000,
    ),
}


def detect_pc_profile() -> PCProfile:
    """Inspect GPU, VRAM, RAM, and CPU cores to recommend an ideal OBS preset."""
    ram_gb = round(psutil.virtual_memory().total / (1024**3), 1)
    cpu_cores = psutil.cpu_count(logical=True) or 4
    gpu_name = "Integrated / Standard GPU"
    vram_gb = 0.0
    is_nvidia = False

    try:
        import pynvml

        pynvml.nvmlInit()
        handle = pynvml.nvmlDeviceGetHandleByIndex(0)
        raw_name = pynvml.nvmlDeviceGetName(handle)
        gpu_name = raw_name.decode("utf-8", "ignore") if isinstance(raw_name, bytes) else str(raw_name)
        vram_gb = round(pynvml.nvmlDeviceGetMemoryInfo(handle).total / (1024**3), 1)
        is_nvidia = True
        pynvml.nvmlShutdown()
    except Exception:
        pass

    if is_nvidia and vram_gb >= 10.0 and ram_gb >= 16.0:
        rec = "ultra"
        advice = f"Your {gpu_name} ({vram_gb}GB VRAM) handles Ultra 1440p 60fps effortlessly with NVENC."
    elif is_nvidia and vram_gb >= 6.0 and ram_gb >= 16.0:
        rec = "high"
        advice = f"Recommended: High 1080p 60fps (NVENC CQP 18) for sharp clips on {gpu_name}."
    elif is_nvidia or (ram_gb >= 12.0 and cpu_cores >= 8):
        rec = "balanced"
        advice = "Recommended: Balanced 1080p 60fps for smooth gameplay without frame drops."
    else:
        rec = "low"
        advice = "Recommended: Low 720p 30fps to keep game FPS high and disk usage light."

    return PCProfile(
        gpu_name=gpu_name,
        vram_gb=vram_gb,
        ram_gb=ram_gb,
        cpu_cores=cpu_cores,
        recommended_preset=rec,
        advice_text=advice,
    )


def get_active_obs_profile_dir(mode: str | None = None) -> Path | None:
    use_mode = mode or _ACTIVE_OBS_MODE
    if use_mode == "embedded":
        try:
            from core.obs_engine import get_engine_profile_dir

            emb_prof = get_engine_profile_dir()
            if emb_prof is not None and (emb_prof / "basic.ini").is_file():
                return emb_prof
        except Exception:
            pass

    appdata = os.environ.get("APPDATA", "")
    profiles_dir = Path(appdata) / "obs-studio" / "basic" / "profiles"
    if not profiles_dir.is_dir():
        return None

    user_ini = Path(appdata) / "obs-studio" / "user.ini"
    if user_ini.is_file():
        try:
            for line in user_ini.read_text(encoding="utf-8-sig", errors="ignore").splitlines():
                if line.startswith("ProfileDir="):
                    val = line.split("=", 1)[1].strip()
                    cand = profiles_dir / val
                    if cand.is_dir():
                        return cand
        except Exception:
            pass

    for p in profiles_dir.iterdir():
        if p.is_dir() and (p / "basic.ini").is_file():
            return p
    return None


def read_obs_settings_summary(mode: str | None = None) -> dict:
    """Read current Replay Buffer duration, resolution, FPS, and encoder from active OBS profile."""
    prof = get_active_obs_profile_dir(mode)
    result = {
        "profile_name": prof.name if prof else "None",
        "replay_seconds": 60,
        "width": 1920,
        "height": 1080,
        "fps": 60,
        "encoder": "obs_nvenc_h264_tex",
        "rec_format": "hybrid_mp4",
        "rate_control": "CQP",
        "cqp": 18,
        "bitrate": 16000,
        "preset2": "p5",
        "audio_bitrate": 192,
    }
    if not prof:
        return result

    ini_path = prof / "basic.ini"
    if ini_path.is_file():
        cp = configparser.ConfigParser(interpolation=None)
        cp.optionxform = str
        try:
            cp.read(ini_path, encoding="utf-8-sig")
            out_mode = cp.get("Output", "Mode", fallback="Simple")
            sec = "AdvOut" if out_mode.lower().startswith("adv") else "SimpleOutput"
            result["replay_seconds"] = int(cp.get(sec, "RecRBTime", fallback="60"))
            result["width"] = int(cp.get("Video", "OutputCX", fallback="1920"))
            result["height"] = int(cp.get("Video", "OutputCY", fallback="1080"))
            result["fps"] = int(cp.get("Video", "FPSCommon", fallback="60"))
            result["rec_format"] = cp.get(
                "AdvOut", "RecFormat2", fallback=cp.get("SimpleOutput", "RecFormat2", fallback="hybrid_mp4")
            )
            result["audio_bitrate"] = int(cp.get("AdvOut", "Track1Bitrate", fallback="192"))
            result["encoder"] = cp.get(
                "AdvOut",
                "RecEncoder",
                fallback=cp.get("SimpleOutput", "RecEncoder", fallback="obs_nvenc_h264_tex"),
            )
        except Exception:
            pass

    enc_json = prof / "recordEncoder.json"
    if enc_json.is_file():
        try:
            data = json.loads(enc_json.read_text(encoding="utf-8"))
            result["rate_control"] = str(data.get("rate_control", "CQP")).upper()
            if "cqp" in data:
                result["cqp"] = int(data["cqp"])
            elif "crf" in data:
                result["cqp"] = int(data["crf"])
            if "bitrate" in data:
                result["bitrate"] = int(data["bitrate"])
            if "preset2" in data:
                result["preset2"] = str(data["preset2"])
        except Exception:
            pass
    return result


def _write_obs_ini_preserving_case(ini_path: Path, updates: dict[str, dict[str, str]]) -> None:
    cp = configparser.ConfigParser(interpolation=None)
    cp.optionxform = str
    cp.read(ini_path, encoding="utf-8-sig")
    for section, kv in updates.items():
        if not cp.has_section(section):
            cp.add_section(section)
        for k, v in kv.items():
            cp.set(section, k, str(v))
    with open(ini_path, "w", encoding="utf-8") as f:
        cp.write(f, space_around_delimiters=False)


def update_obs_replay_duration(seconds: int, mode: str | None = None) -> tuple[bool, str]:
    """Update RecRBTime in the active OBS profile (both AdvOut and SimpleOutput)."""
    prof = get_active_obs_profile_dir(mode)
    if not prof or not (prof / "basic.ini").is_file():
        return False, "Active OBS profile not found. Launch OBS once first."

    secs = max(10, min(3600, int(seconds)))
    # Estimate safe RAM limit (roughly 4MB/s for high quality)
    rb_size = max(512, min(4096, int((secs / 60.0) * 256)))
    _write_obs_ini_preserving_case(
        prof / "basic.ini",
        {
            "SimpleOutput": {"RecRB": "true", "RecRBTime": str(secs), "RecRBSize": str(rb_size)},
            "AdvOut": {"RecRB": "true", "RecRBTime": str(secs), "RecRBSize": str(rb_size)},
        },
    )
    return True, f"Replay Buffer set to {secs}s ({secs/60:.1f} min)."


def apply_obs_quality_settings(
    width: int,
    height: int,
    fps: int,
    encoder: str,
    cqp: int,
    bitrate_kbps: int = 16000,
    mode: str | None = None,
    rec_format: str = "hybrid_mp4",
    rate_control: str = "CQP",
    nvenc_preset: str = "p5",
    audio_bitrate: int = 192,
) -> tuple[bool, str]:
    """Write video resolution, FPS, codec, container format, rate control & audio bitrate into OBS profile."""
    prof = get_active_obs_profile_dir(mode)
    if not prof or not (prof / "basic.ini").is_file():
        return False, "Active OBS profile not found. Launch Engine once first."

    use_nvenc = "nvenc" in encoder.lower() or "hevc" in encoder.lower() or "av1" in encoder.lower()
    adv_enc = encoder if encoder.startswith("obs_") else ("obs_nvenc_h264_tex" if use_nvenc else "obs_x264")
    simple_enc = "nvenc" if use_nvenc else "x264"
    fmt = rec_format if rec_format in ("hybrid_mp4", "mkv", "mp4") else "hybrid_mp4"
    ab = max(128, min(320, int(audio_bitrate)))

    _write_obs_ini_preserving_case(
        prof / "basic.ini",
        {
            "Video": {
                "OutputCX": str(width),
                "OutputCY": str(height),
                "FPSType": "0",
                "FPSCommon": str(fps),
            },
            "AdvOut": {
                "RecEncoder": adv_enc,
                "RecFormat2": fmt,
                "Track1Bitrate": str(ab),
                "Track2Bitrate": str(ab),
                "Track3Bitrate": str(ab),
                "Track4Bitrate": str(ab),
            },
            "SimpleOutput": {
                "RecEncoder": simple_enc,
                "RecFormat2": fmt,
                "VBitrate": str(bitrate_kbps),
                "ABitrate": str(ab),
            },
        },
    )

    enc_json = prof / "recordEncoder.json"
    enc_data: dict = {}
    if enc_json.is_file():
        try:
            enc_data = json.loads(enc_json.read_text(encoding="utf-8"))
        except Exception:
            enc_data = {}

    rc = rate_control.upper() if rate_control.upper() in ("CQP", "CBR", "VBR", "CRF") else "CQP"
    if use_nvenc:
        enc_data["rate_control"] = "CQP" if rc in ("CQP", "CRF") else rc
        enc_data["cqp"] = int(cqp)
        enc_data["bitrate"] = int(bitrate_kbps)
        enc_data["preset2"] = nvenc_preset if nvenc_preset in ("p4", "p5", "p6") else "p5"
    else:
        enc_data["rate_control"] = "CRF" if rc in ("CQP", "CRF") else rc
        enc_data["crf"] = int(cqp)
        enc_data["bitrate"] = int(bitrate_kbps)
        enc_data["preset"] = "veryfast"

    enc_json.write_text(json.dumps(enc_data, indent=4), encoding="utf-8")
    return True, f"Applied {width}x{height}@{fps}fps ({adv_enc} • {fmt.upper()} • {rc} {cqp})."


def apply_capture_source_mode(capture_mode: str, mode: str | None = None) -> tuple[bool, str]:
    """Configure Display Capture vs Game Capture visibility inside embedded ClipVault scene JSON."""
    use_mode = mode or _ACTIVE_OBS_MODE
    if use_mode != "embedded":
        return True, "Capture mode updated."
    try:
        from core.obs_engine import EMBEDDED_SCENE_NAME, get_engine_config_root

        cfg_root = get_engine_config_root()
        if cfg_root is None:
            return False, "Engine config folder not found."
        scene_file = cfg_root / "basic" / "scenes" / f"{EMBEDDED_SCENE_NAME}.json"
        if not scene_file.is_file():
            return False, "Scene file not initialized yet."
        doc = json.loads(scene_file.read_text(encoding="utf-8"))
        want_display = capture_mode in ("screen", "auto")
        want_game = capture_mode in ("game", "auto")
        for src in doc.get("sources", []):
            if src.get("id") == "scene":
                for it in src.get("settings", {}).get("items", []):
                    name = it.get("name", "")
                    if name == "Display Capture":
                        it["visible"] = want_display
                    elif name == "Game Capture":
                        it["visible"] = want_game
        scene_file.write_text(json.dumps(doc, indent=4), encoding="utf-8")
        return True, f"Capture mode set to {capture_mode}."
    except Exception as exc:
        return False, str(exc)

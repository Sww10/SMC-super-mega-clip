"""Media scanning, metadata cache, FFmpeg lossless trim, multi-track audio mixer, Discord compress, and clipboard copy."""

from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import hashlib
import json
import os
import re
import shutil
import subprocess
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

import cv2
import imageio_ffmpeg

from config import CACHE_DIR, DATA_DIR, THUMBS_DIR
from core.game_detector import clean_game_name, detect_active_game

_GENERIC_READ = 0x80000000
_OPEN_EXISTING = 3
_FILE_ATTRIBUTE_NORMAL = 0x80
_INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value


def is_video_file_ready(path: Path, min_bytes: int = 8192) -> bool:
    """Return True only when the video file exists, is non-empty, and is no longer locked for writing by OBS/FFmpeg."""
    try:
        st = path.stat()
        if st.st_size < min_bytes:
            return False
        k32 = ctypes.windll.kernel32
        k32.CreateFileW.restype = wt.HANDLE
        handle = k32.CreateFileW(
            str(path),
            _GENERIC_READ,
            0,  # Exclusive share test: fails if OBS or FFmpeg is still writing!
            None,
            _OPEN_EXISTING,
            _FILE_ATTRIBUTE_NORMAL,
            None,
        )
        if not handle or handle == _INVALID_HANDLE_VALUE:
            return False
        k32.CloseHandle(handle)
        return True
    except Exception:
        return False

VIDEO_EXTENSIONS = {".mp4", ".mkv", ".mov", ".flv", ".ts", ".avi", ".webm"}
MP4_EXPORT_DIR = CACHE_DIR / "mp4_exports"
WAVEFORM_DIR = CACHE_DIR / "waveforms"
SCRUB_DIR = CACHE_DIR / "scrub_frames"
SNAP_DIR = CACHE_DIR / "snaps"
META_CACHE_FILE = DATA_DIR / "clips_meta.json"
_META_LOCK = threading.Lock()
_META_CACHE: dict[str, dict] | None = None


@dataclass
class ClipInfo:
    path: Path
    name: str
    game: str
    size_bytes: int
    created_at: float
    duration_sec: float = 0.0
    width: int = 0
    height: int = 0
    fps: float = 0.0
    thumb_path: Path | None = None
    markers: list[float] = field(default_factory=list)


MARKERS_FILE = DATA_DIR / "clip_markers.json"
_MARKERS_CACHE: dict[str, list[float]] | None = None


def _load_markers_cache() -> dict[str, list[float]]:
    global _MARKERS_CACHE
    if _MARKERS_CACHE is not None:
        return _MARKERS_CACHE
    with _META_LOCK:
        if _MARKERS_CACHE is None:
            if MARKERS_FILE.is_file():
                try:
                    raw = json.loads(MARKERS_FILE.read_text(encoding="utf-8"))
                    _MARKERS_CACHE = {k: [float(x) for x in v] for k, v in raw.items() if isinstance(v, list)}
                except Exception:
                    _MARKERS_CACHE = {}
            else:
                _MARKERS_CACHE = {}
    return _MARKERS_CACHE


def _save_markers_cache() -> None:
    mc = _load_markers_cache()
    with _META_LOCK:
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        MARKERS_FILE.write_text(json.dumps(mc, ensure_ascii=False, indent=2), encoding="utf-8")


def get_clip_markers(path: Path) -> list[float]:
    mc = _load_markers_cache()
    key = str(path)
    if key in mc:
        return list(mc[key])
    try:
        res_key = str(path.resolve())
        if res_key in mc:
            return list(mc[res_key])
    except Exception:
        pass
    return []


def set_clip_markers(path: Path, markers: list[float]) -> list[float]:
    cleaned: list[float] = []
    for m in sorted(float(x) for x in markers if x >= 0.0):
        if not cleaned or (m - cleaned[-1]) >= 1.2:
            cleaned.append(round(m, 2))
    mc = _load_markers_cache()
    key = str(path)
    if cleaned:
        mc[key] = cleaned
    else:
        mc.pop(key, None)
    _save_markers_cache()
    return cleaned


def add_clip_marker(path: Path, sec: float) -> list[float]:
    cur = get_clip_markers(path)
    cur.append(max(0.0, float(sec)))
    return set_clip_markers(path, cur)


def rename_clip_markers(old_path: Path, new_path: Path) -> None:
    old_m = get_clip_markers(old_path)
    if old_m:
        mc = _load_markers_cache()
        mc.pop(str(old_path), None)
        mc[str(new_path)] = old_m
        _save_markers_cache()


def format_duration(seconds: float) -> str:
    total = max(0, int(round(seconds)))
    h, rem = divmod(total, 3600)
    m, s = divmod(rem, 60)
    if h > 0:
        return f"{h:02d}:{m:02d}:{s:02d}"
    return f"{m:02d}:{s:02d}"


def format_size(num_bytes: int) -> str:
    mb = num_bytes / (1024 * 1024)
    if mb >= 1024:
        return f"{mb / 1024:.2f} GB"
    return f"{mb:.1f} MB"


def _load_meta_cache() -> dict[str, dict]:
    global _META_CACHE
    if _META_CACHE is not None:
        return _META_CACHE
    with _META_LOCK:
        if _META_CACHE is None:
            if META_CACHE_FILE.is_file():
                try:
                    _META_CACHE = json.loads(META_CACHE_FILE.read_text(encoding="utf-8"))
                except Exception:
                    _META_CACHE = {}
            else:
                _META_CACHE = {}
    return _META_CACHE


def save_meta_cache() -> None:
    cache = _load_meta_cache()
    with _META_LOCK:
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        META_CACHE_FILE.write_text(
            json.dumps(cache, ensure_ascii=False),
            encoding="utf-8",
        )


def apply_cached_meta(clip: ClipInfo) -> bool:
    """Populate clip metadata/thumb from in-memory/disk cache in O(1)."""
    cache = _load_meta_cache()
    entry = cache.get(str(clip.path))
    if not entry:
        return False
    if abs(float(entry.get("mtime", 0)) - clip.created_at) > 0.5 or entry.get("size") != clip.size_bytes:
        return False

    if float(entry.get("duration_sec", 0.0) or 0.0) <= 0.0:
        return False  # an earlier failed probe: look again
    clip.duration_sec = float(entry.get("duration_sec", 0.0))
    clip.width = int(entry.get("width", 0))
    clip.height = int(entry.get("height", 0))
    clip.fps = float(entry.get("fps", 0.0))
    tp = entry.get("thumb_path", "")
    if tp and Path(tp).is_file():
        clip.thumb_path = Path(tp)
        return True
    return False


def _fast_walk_videos(root: Path) -> list[tuple[Path, os.stat_result]]:
    results: list[tuple[Path, os.stat_result]] = []
    stack = [root]
    while stack:
        current = stack.pop()
        try:
            with os.scandir(current) as it:
                for entry in it:
                    name = entry.name
                    if name == ".cache" or name.startswith("."):
                        continue
                    try:
                        if entry.is_dir(follow_symlinks=False):
                            stack.append(Path(entry.path))
                        elif entry.is_file(follow_symlinks=False):
                            ext = os.path.splitext(name)[1].lower()
                            if ext in VIDEO_EXTENSIONS:
                                st = entry.stat()
                                if st.st_size >= 8192:
                                    results.append((Path(entry.path), st))
                    except OSError:
                        continue
        except OSError:
            continue
    return results


def scan_clips(
    clips_dir: str,
    auto_folder: bool = True,
    imported_paths: list[str] | None = None,
    extra_folders: list[str] | None = None,
) -> list[ClipInfo]:
    """Fast scan using os.scandir + smart game name cleanup + optional manual-import filtering."""
    clips: list[ClipInfo] = []
    seen: set[str] = set()
    root = Path(clips_dir) if clips_dir else None

    if auto_folder and root is not None and root.exists():
        for p, st in _fast_walk_videos(root):
            try:
                if not is_video_file_ready(p):
                    continue
                sp = str(p.resolve())
                if sp in seen:
                    continue
                seen.add(sp)
                rel = p.relative_to(root)
                raw_game = rel.parts[0] if len(rel.parts) > 1 else "General"
                clip = ClipInfo(
                    path=p,
                    name=p.stem,
                    game=clean_game_name(raw_game, p.name),
                    size_bytes=st.st_size,
                    created_at=st.st_mtime,
                    markers=get_clip_markers(p),
                )
                apply_cached_meta(clip)
                clips.append(clip)
            except Exception:
                continue

    # Folders the user added in Settings > Library (files are only read, never moved).
    for raw_folder in extra_folders or []:
        try:
            froot = Path(raw_folder)
            if not froot.is_dir():
                continue
            for p, st in _fast_walk_videos(froot):
                try:
                    sp = str(p.resolve())
                    if sp in seen:
                        continue
                    if not is_video_file_ready(p):
                        continue
                    seen.add(sp)
                    rel = p.relative_to(froot)
                    raw_game = rel.parts[0] if len(rel.parts) > 1 else froot.name
                    clip = ClipInfo(
                        path=p,
                        name=p.stem,
                        game=clean_game_name(raw_game, p.name),
                        size_bytes=st.st_size,
                        created_at=st.st_mtime,
                        markers=get_clip_markers(p),
                    )
                    apply_cached_meta(clip)
                    clips.append(clip)
                except Exception:
                    continue
        except Exception:
            continue

    for raw_imp in imported_paths or []:
        try:
            p = Path(raw_imp)
            if not p.is_file():
                continue
            sp = str(p.resolve())
            if sp in seen:
                continue
            seen.add(sp)
            st = p.stat()
            raw_game = p.parent.name if root and p.parent != root else "Imported"
            clip = ClipInfo(
                path=p,
                name=p.stem,
                game=clean_game_name(raw_game, p.name),
                size_bytes=st.st_size,
                created_at=st.st_mtime,
            )
            apply_cached_meta(clip)
            clips.append(clip)
        except Exception:
            continue

    clips.sort(key=lambda c: c.created_at, reverse=True)
    return clips


def probe_and_thumbnail(clip: ClipInfo) -> ClipInfo:
    """Extract video metadata and thumbnail only if not already cached."""
    if apply_cached_meta(clip):
        if not clip.markers:
            clip.markers = get_clip_markers(clip.path)
        return clip

    if not is_video_file_ready(clip.path):
        if not clip.markers:
            clip.markers = get_clip_markers(clip.path)
        return clip

    THUMBS_DIR.mkdir(parents=True, exist_ok=True)
    key = hashlib.md5(f"{clip.path}|{clip.created_at}".encode("utf-8")).hexdigest()
    thumb = THUMBS_DIR / f"{key}.jpg"

    cap = cv2.VideoCapture(str(clip.path))
    try:
        if cap.isOpened():
            fps = cap.get(cv2.CAP_PROP_FPS) or 0.0
            frames = cap.get(cv2.CAP_PROP_FRAME_COUNT) or 0.0
            width = int(cap.get(cv2.CAP_PROP_FRAME_WIDTH) or 0)
            height = int(cap.get(cv2.CAP_PROP_FRAME_HEIGHT) or 0)
            clip.fps = fps
            clip.width = width
            clip.height = height
            if fps > 0 and frames > 0:
                clip.duration_sec = frames / fps

            if not thumb.is_file() and frames > 0:
                target_frame = min(int(frames * 0.15), max(0, int(frames) - 1))
                cap.set(cv2.CAP_PROP_POS_FRAMES, target_frame)
                ok, frame = cap.read()
                if not ok:
                    cap.set(cv2.CAP_PROP_POS_FRAMES, 0)
                    ok, frame = cap.read()
                if ok and frame is not None:
                    resized = cv2.resize(frame, (320, 180), interpolation=cv2.INTER_AREA)
                    enc_ok, buf = cv2.imencode(".jpg", resized, [cv2.IMWRITE_JPEG_QUALITY, 82])
                    if enc_ok:
                        thumb.write_bytes(buf.tobytes())
    finally:
        cap.release()

    if clip.duration_sec <= 0:  # OpenCV could not tell (some remuxed files): ask ffmpeg
        clip.duration_sec = media_duration_sec(clip.path)
    if not thumb.is_file() and clip.duration_sec > 0:
        try:
            subprocess.run(
                [
                    imageio_ffmpeg.get_ffmpeg_exe(), "-nostdin", "-y", "-ss", f"{clip.duration_sec * 0.15:.2f}",
                    "-i", str(clip.path), "-frames:v", "1", "-vf", "scale=320:180", "-q:v", "4", str(thumb),
                ],
                capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=30,
            )
        except Exception:
            pass

    if thumb.is_file():
        clip.thumb_path = thumb

    if clip.duration_sec <= 0:
        return clip  # do not cache a failed probe: the next scan tries again

    cache = _load_meta_cache()
    with _META_LOCK:
        cache[str(clip.path)] = {
            "mtime": clip.created_at,
            "size": clip.size_bytes,
            "duration_sec": clip.duration_sec,
            "width": clip.width,
            "height": clip.height,
            "fps": clip.fps,
            "thumb_path": str(thumb) if thumb.is_file() else "",
        }
    if not clip.markers:
        clip.markers = get_clip_markers(clip.path)
    return clip


def launch_in_mpc(clip_path: Path, mpc_path: str, fullscreen: bool = False) -> bool:
    """Open the clip directly in MPC-HC with user's configured plugins/codecs."""
    exe = Path(mpc_path)
    if not exe.is_file():
        return False
    args = [str(exe), str(clip_path), "/play"]
    if fullscreen:
        args.append("/fullscreen")
    subprocess.Popen(args, creationflags=subprocess.DETACHED_PROCESS)
    return True


def _trim_clip_raw(
    input_path: Path,
    start_sec: float,
    end_sec: float,
    output_path: Path,
    lossless: bool = True,
    seek_pad: float = 0.0,
) -> tuple[bool, str]:
    """Trim a video clip preserving all audio tracks (-map 0) using exact -ss + -t duration.

    `seek_pad` moves only the *seek* later (the length still counts from start_sec): with stream copy, ffmpeg
    lands on the keyframe at or before the seek point, and a seek placed exactly on a keyframe can fall back to
    the previous one when the file's timestamps start slightly negative."""
    if end_sec <= start_sec:
        return False, "End time must be greater than start time"

    dur_sec = max(0.05, float(end_sec) - float(start_sec))
    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    cmd = [
        ffmpeg_exe,
        "-nostdin",
        "-y",
        "-ss",
        f"{start_sec + seek_pad:.3f}",
        "-i",
        str(input_path),
        "-t",
        f"{dur_sec:.3f}",
        "-map",
        "0:v?",
        "-map",
        "0:a?",
    ]
    if lossless:
        cmd.extend(["-c", "copy", "-avoid_negative_ts", "make_zero"])
    else:
        cmd.extend(["-c:v", "libx264", "-crf", "18", "-preset", "veryfast", "-c:a", "aac", "-b:a", "192k"])
    if output_path.suffix.lower() == ".mp4":
        cmd.extend(["-movflags", "+faststart"])
    cmd.append(str(output_path))

    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
            timeout=120,
        )
        if proc.returncode == 0 and output_path.is_file() and output_path.stat().st_size > 1024:
            return True, str(output_path)
        if output_path.is_file():
            output_path.unlink(missing_ok=True)
        # Fallback if lossless copy into .mp4 hit an incompatible audio codec
        if lossless and output_path.suffix.lower() == ".mp4":
            fb_cmd = [
                ffmpeg_exe,
                "-nostdin",
                "-y",
                "-ss",
                f"{start_sec:.3f}",
                "-i",
                str(input_path),
                "-t",
                f"{dur_sec:.3f}",
                "-map",
                "0:v?",
                "-map",
                "0:a?",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-avoid_negative_ts",
                "make_zero",
                "-movflags",
                "+faststart",
                str(output_path),
            ]
            fb = subprocess.run(
                fb_cmd,
                capture_output=True,
                text=True,
                creationflags=subprocess.CREATE_NO_WINDOW,
                timeout=120,
            )
            if fb.returncode == 0 and output_path.is_file() and output_path.stat().st_size > 1024:
                return True, str(output_path)
        return False, proc.stderr[-400:] if proc.stderr else "Trim failed"
    except Exception as exc:
        return False, str(exc)


def _trim_and_merge_segments_raw(
    input_path: Path,
    segments: list[tuple[float, float]],
    output_path: Path,
    track_gains: list[float] | None = None,
    track_regions: dict[int, list[tuple[float, float, float]]] | None = None,
) -> tuple[bool, str]:
    """Trim multiple (start, end) segments and merge them into one seamless MP4 file."""
    valid = [(max(0.0, s), e) for s, e in segments if e > s + 0.05]
    if not valid:
        return False, "No valid cut segments"
    has_audio_edits = track_gains is not None or bool(track_regions)
    if len(valid) == 1 and not has_audio_edits:
        return _trim_clip_raw(input_path, valid[0][0], valid[0][1], output_path, lossless=True)
    if len(valid) == 1 and has_audio_edits:
        gains = track_gains if track_gains is not None else [1.0]
        return export_audio_mix(
            input_path,
            output_path,
            gains,
            start_sec=valid[0][0],
            end_sec=valid[0][1],
            track_regions=track_regions,
        )

    import tempfile

    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)
        seg_files: list[Path] = []
        for idx, (s, e) in enumerate(valid):
            seg_ts = td_path / f"seg_{idx:03d}.ts"
            dur = max(0.05, e - s)
            if has_audio_edits:
                tmp_mp4 = td_path / f"mix_{idx:03d}.mp4"
                gains = track_gains if track_gains is not None else [1.0]
                ok_m, err_m = export_audio_mix(
                    input_path, tmp_mp4, gains, start_sec=s, end_sec=e, track_regions=track_regions
                )
                if not ok_m:
                    return False, err_m
                remux = subprocess.run(
                    [
                        ffmpeg_exe, "-nostdin", "-y", "-i", str(tmp_mp4),
                        "-c", "copy", "-f", "mpegts", str(seg_ts),
                    ],
                    capture_output=True, text=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=120,
                )
                if remux.returncode != 0 or not seg_ts.is_file():
                    seg_files = []
                    break
            else:
                res = subprocess.run(
                    [
                        ffmpeg_exe, "-nostdin", "-y",
                        "-ss", f"{s:.3f}", "-i", str(input_path), "-t", f"{dur:.3f}",
                        "-map", "0:v:0", "-map", "0:a?",
                        "-c:v", "copy", "-c:a", "aac", "-b:a", "192k",
                        "-avoid_negative_ts", "make_zero", "-f", "mpegts", str(seg_ts),
                    ],
                    capture_output=True, text=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=120,
                )
                if res.returncode != 0 or not seg_ts.is_file():
                    seg_files = []
                    break
            seg_files.append(seg_ts)

        if seg_files:
            list_txt = td_path / "concat.txt"
            list_txt.write_text(
                "\n".join(f"file '{p.as_posix()}'" for p in seg_files),
                encoding="utf-8",
            )
            cat = subprocess.run(
                [
                    ffmpeg_exe, "-nostdin", "-y",
                    "-f", "concat", "-safe", "0", "-i", str(list_txt),
                    "-map", "0", "-c", "copy", "-movflags", "+faststart", str(output_path),
                ],
                capture_output=True, text=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=180,
            )
            if cat.returncode == 0 and output_path.is_file() and output_path.stat().st_size > 1024:
                return True, str(output_path)

        # Fallback: accurate re-encode concat if stream-copy TS failed
        n_aud = max(1, len(inspect_audio_tracks(input_path)))
        filter_parts = []
        concat_inputs = []
        for idx, (s, e) in enumerate(valid):
            parts = [f"[0:v]trim=start={s:.3f}:end={e:.3f},setpts=PTS-STARTPTS[v{idx}]"]
            for a in range(n_aud):
                parts.append(
                    f"[0:a:{a}]atrim=start={s:.3f}:end={e:.3f},asetpts=PTS-STARTPTS[a{idx}_{a}]"
                )
            filter_parts.append(";".join(parts))
            concat_inputs.append(f"[v{idx}]" + "".join(f"[a{idx}_{a}]" for a in range(n_aud)))
        out_labels = "".join(f"[ao{a}]" for a in range(n_aud))
        fc = (
            ";".join(filter_parts)
            + f";{''.join(concat_inputs)}concat=n={len(valid)}:v=1:a={n_aud}[vout]{out_labels}"
        )
        aud_maps: list[str] = []
        for a in range(n_aud):
            aud_maps.extend(["-map", f"[ao{a}]"])
        fb = subprocess.run(
            [
                ffmpeg_exe, "-nostdin", "-y", "-i", str(input_path),
                "-filter_complex", fc,
                "-map", "[vout]", *aud_maps,
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "18",
                "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", str(output_path),
            ],
            capture_output=True, text=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=300,
        )
        if fb.returncode == 0 and output_path.is_file() and output_path.stat().st_size > 1024:
            return True, str(output_path)
        return False, fb.stderr[-300:] if fb.stderr else "Multi-cut merge failed"


def _audio_stream_count(path: Path) -> int:
    try:
        return len(inspect_audio_tracks(path))
    except Exception:
        return 0


def _verify_audio_kept(source: Path, result: tuple[bool, str], what: str = "Cut") -> tuple[bool, str]:
    """Never hand back a file that lost audio tracks the source had.

    A 4-track recording that comes back with 1 track is a silent data loss, so the
    output is deleted, the source stays untouched, and the failure is reported.
    """
    ok, msg = result
    if not ok:
        return result
    out = Path(msg)
    want = _audio_stream_count(source)
    got = _audio_stream_count(out)
    if want and got < want:
        try:
            out.unlink(missing_ok=True)
        except Exception:
            pass
        return False, f"{what} dropped audio ({got} of {want} tracks kept). Original is untouched."
    return result


def media_duration_sec(path: Path) -> float:
    """Container duration in seconds via `ffmpeg -i` (fast, no thumbnails). 0.0 when unknown."""
    try:
        proc = subprocess.run(
            [imageio_ffmpeg.get_ffmpeg_exe(), "-nostdin", "-hide_banner", "-i", str(path)],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            creationflags=subprocess.CREATE_NO_WINDOW, timeout=15,
        )
        m = re.search(r"Duration:\s*(\d+):(\d+):(\d+(?:\.\d+)?)", proc.stderr or "")
        if m:
            return int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))
    except Exception:
        pass
    return 0.0


def find_keyframe_at_or_after(path: Path, t: float, window: float = 4.0) -> float | None:
    """Time (seconds) of the first video keyframe at or after `t`, or None. Cheap: only keyframes are decoded."""
    try:
        proc = subprocess.run(
            [
                imageio_ffmpeg.get_ffmpeg_exe(), "-nostdin", "-hide_banner", "-skip_frame", "nokey",
                "-ss", f"{max(0.0, t):.3f}", "-t", f"{window:.1f}", "-copyts", "-i", str(path),
                "-map", "0:v:0", "-vf", "showinfo", "-an", "-f", "null", "-",
            ],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            creationflags=subprocess.CREATE_NO_WINDOW, timeout=30,
        )
        for m in re.finditer(r"pts_time:\s*([0-9]+(?:\.[0-9]+)?)", proc.stderr or ""):
            v = float(m.group(1))
            if v >= t - 0.02:
                return v
    except Exception:
        pass
    return None


def trim_clip(
    input_path: Path,
    start_sec: float,
    end_sec: float,
    output_path: Path,
    lossless: bool = True,
    seek_pad: float = 0.0,
) -> tuple[bool, str]:
    """Trim one range, keeping every audio stream; fails loudly if any stream is lost."""
    return _verify_audio_kept(
        input_path, _trim_clip_raw(input_path, start_sec, end_sec, output_path, lossless, seek_pad), "Trim"
    )


def trim_and_merge_segments(
    input_path: Path,
    segments: list[tuple[float, float]],
    output_path: Path,
    track_gains: list[float] | None = None,
    track_regions: dict[int, list[tuple[float, float, float]]] | None = None,
) -> tuple[bool, str]:
    """Merge several ranges into one file. Without mix edits every audio stream must survive."""
    res = _trim_and_merge_segments_raw(input_path, segments, output_path, track_gains, track_regions)
    if track_gains is not None or track_regions:
        return res  # explicit mixdown: a single mixed stream is the intended result
    return _verify_audio_kept(input_path, res, "Merge")



def inspect_audio_tracks(clip_path: Path) -> list[dict]:
    """Inspect all audio streams inside a video clip using bundled ffmpeg.exe."""
    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    try:
        proc = subprocess.run(
            [ffmpeg_exe, "-nostdin", "-hide_banner", "-i", str(clip_path)],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            creationflags=subprocess.CREATE_NO_WINDOW,
            timeout=10,
        )
        text = proc.stderr or ""
    except Exception:
        return []

    tracks: list[dict] = []
    lines = text.splitlines()
    stream_re = re.compile(r"Stream #0:(\d+).*?:\s*Audio:\s*([^,\n]+)(?:,\s*\d+\s*Hz,\s*([^,\n]+))?")
    a_idx = 0
    for idx, line in enumerate(lines):
        m = stream_re.search(line)
        if not m:
            continue
        stream_id = int(m.group(1))
        codec = m.group(2).strip()
        channels = (m.group(3) or "stereo").strip()
        title = f"Track {a_idx + 1}"
        # Look ahead for Metadata -> title : ...
        for look in range(idx + 1, min(len(lines), idx + 6)):
            nxt = lines[look]
            if "Stream #" in nxt:
                break
            tm = re.search(r"^\s*title\s*:\s*(.+)$", nxt, re.IGNORECASE)
            if tm:
                found_title = tm.group(1).strip()
                if found_title:
                    title = found_title
                break
        tracks.append(
            {
                "audio_index": a_idx,
                "stream_id": stream_id,
                "title": title,
                "codec": codec,
                "channels": channels,
            }
        )
        a_idx += 1
    return tracks


def _build_audio_filter_complex(
    track_gains: list[float],
    trim_s: float = 0.0,
    trim_e: float = 1e9,
    track_regions: dict[int, list[tuple[float, float, float]]] | None = None,
) -> str | None:
    """Build FFmpeg filter_complex mixing active audio streams with optional per-track time mute regions."""
    active = [(idx, max(0.0, min(2.5, float(g)))) for idx, g in enumerate(track_gains) if g > 0.01]
    if not active:
        return None
    filter_parts = []
    mix_inputs = []
    regions_map = track_regions or {}
    for pos, (a_idx, gain) in enumerate(active):
        label = f"a{pos}"
        chain = f"[0:a:{a_idx}]volume={gain:.2f}"
        for rs, re_, rvol in regions_map.get(a_idx, []):
            if re_ <= trim_s or rs >= trim_e:
                continue
            loc_s = max(0.0, float(rs) - trim_s)
            loc_e = max(loc_s + 0.02, min(trim_e, float(re_)) - trim_s)
            rv = max(0.0, min(2.0, float(rvol)))
            chain += f",volume=enable='between(t,{loc_s:.3f},{loc_e:.3f})':volume={rv:.2f}"
        filter_parts.append(f"{chain}[{label}]")
        mix_inputs.append(f"[{label}]")
    if len(active) == 1:
        return filter_parts[0].rsplit("[a0]", 1)[0] + "[aout]"
    return ";".join(filter_parts) + f";{''.join(mix_inputs)}amix=inputs={len(active)}:duration=longest:normalize=0[aout]"


def export_audio_mix(
    input_path: Path,
    output_path: Path,
    track_gains: list[float],
    start_sec: float | None = None,
    end_sec: float | None = None,
    track_regions: dict[int, list[tuple[float, float, float]]] | None = None,
) -> tuple[bool, str]:
    """Mix/adjust per-track volumes and time-based mute/duck regions while keeping video lossless (-c:v copy)."""
    if not track_gains:
        return False, "No audio tracks selected"

    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    cmd = [ffmpeg_exe, "-nostdin", "-y"]
    has_trim = start_sec is not None and end_sec is not None and end_sec > start_sec
    trim_s = float(start_sec) if has_trim else 0.0
    trim_e = float(end_sec) if has_trim else 1e9
    if has_trim:
        cmd.extend(["-ss", f"{trim_s:.3f}"])
    cmd.extend(["-i", str(input_path)])
    if has_trim:
        cmd.extend(["-t", f"{max(0.05, trim_e - trim_s):.3f}"])

    filter_complex = _build_audio_filter_complex(track_gains, trim_s, trim_e, track_regions)
    if not filter_complex:
        return False, "All audio tracks are muted (raise at least one track above 0%)"

    cmd.extend(
        [
            "-filter_complex",
            filter_complex,
            "-map",
            "0:v:0",
            "-map",
            "[aout]",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-avoid_negative_ts",
            "make_zero",
        ]
    )
    if output_path.suffix.lower() == ".mp4":
        cmd.extend(["-movflags", "+faststart"])
    cmd.append(str(output_path))

    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
            timeout=180,
        )
        if proc.returncode == 0 and output_path.is_file() and output_path.stat().st_size > 1024:
            return True, str(output_path)
        if output_path.is_file():
            output_path.unlink(missing_ok=True)
        return False, proc.stderr[-400:] if proc.stderr else "Audio mix export failed"
    except Exception as exc:
        return False, str(exc)


def _resolve_mix_filter_for_clip(
    clip_path: Path,
    track_gains: list[float] | None = None,
    track_regions: dict[int, list[tuple[float, float, float]]] | None = None,
) -> str | None:
    tracks = inspect_audio_tracks(clip_path)
    if not tracks:
        return None
    if track_gains is not None:
        gains = list(track_gains[: len(tracks)])
        if len(gains) < len(tracks):
            gains.extend([1.0] * (len(tracks) - len(gains)))
        return _build_audio_filter_complex(gains, track_regions=track_regions)
    if len(tracks) > 1:
        return _build_audio_filter_complex([1.0] * len(tracks), track_regions=track_regions)
    if track_regions:
        return _build_audio_filter_complex([1.0] * len(tracks), track_regions=track_regions)
    return None


def compress_for_discord(
    input_path: Path,
    output_path: Path,
    duration_sec: float,
    target_mb: float = 9.2,
    track_gains: list[float] | None = None,
    track_regions: dict[int, list[tuple[float, float, float]]] | None = None,
    on_progress=None,
) -> tuple[bool, str]:
    """Compress a clip to fit under Discord's upload limit, keeping the edited audio mix.

    Runs ffmpeg with live progress (on_progress(fraction 0..1)); 60 fps is dropped to 30 for the
    small targets so it finishes in a fraction of the time.
    """
    dur = max(1.0, float(duration_sec or 15.0))
    total_kbps = max(250, int((target_mb * 8192.0) / dur))
    audio_kbps = 96 if total_kbps > 400 else 64
    video_kbps = max(150, total_kbps - audio_kbps)

    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    fc = _resolve_mix_filter_for_clip(input_path, track_gains, track_regions)
    cmd = [ffmpeg_exe, "-nostdin", "-y", "-v", "error", "-progress", "pipe:1", "-nostats",
           "-i", str(input_path)]
    if fc:
        cmd.extend(["-filter_complex", fc, "-map", "0:v:0", "-map", "[aout]"])
    else:
        cmd.extend(["-map", "0:v:0", "-map", "0:a:0?"])
    vf = "scale='min(1280,iw)':-2"
    if target_mb < 30:
        vf += ",fps=30"
    cmd.extend([
        "-vf", vf,
        "-c:v", "libx264",
        "-b:v", f"{video_kbps}k",
        "-maxrate", f"{int(video_kbps * 1.25)}k",
        "-bufsize", f"{int(video_kbps * 2)}k",
        "-preset", "veryfast",
        "-c:a", "aac", "-b:a", f"{audio_kbps}k", "-ac", "2",
        "-movflags", "+faststart",
        str(output_path),
    ])
    try:
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        err_chunks: list[str] = []

        def _drain_err() -> None:
            try:
                for line in proc.stderr:  # type: ignore[union-attr]
                    err_chunks.append(line)
            except Exception:
                pass

        import threading as _th
        import time as _t

        _th.Thread(target=_drain_err, daemon=True).start()
        started = _t.time()
        for line in proc.stdout:  # type: ignore[union-attr]
            if line.startswith("out_time_ms="):
                try:
                    done = int(line.split("=", 1)[1]) / 1_000_000.0
                    if on_progress:
                        on_progress(max(0.0, min(0.99, done / dur)))
                except (ValueError, ZeroDivisionError):
                    pass
            if _t.time() - started > 900:
                proc.kill()
                return False, "Took too long"
        proc.wait(timeout=30)
        if proc.returncode == 0 and output_path.is_file() and output_path.stat().st_size > 1024:
            if on_progress:
                on_progress(1.0)
            return True, str(output_path)
        err = "".join(err_chunks)[-300:]
        return False, err or "Compression failed"
    except Exception as exc:
        return False, str(exc)


def convert_to_mp4(
    clip_path: Path,
    track_gains: list[float] | None = None,
    track_regions: dict[int, list[tuple[float, float, float]]] | None = None,
) -> tuple[bool, Path | str]:
    """Convert clip to universal MP4 mixing all edited/isolated audio tracks so Discord plays every voice."""
    if not clip_path.is_file():
        return False, "File not found"

    fc = _resolve_mix_filter_for_clip(clip_path, track_gains, track_regions)
    if clip_path.suffix.lower() == ".mp4" and fc is None:
        return True, clip_path

    MP4_EXPORT_DIR.mkdir(parents=True, exist_ok=True)
    sig_src = json.dumps({"g": track_gains, "r": track_regions}, sort_keys=True) if fc else "plain"
    sig_hash = hashlib.md5(sig_src.encode("utf-8")).hexdigest()[:8]
    out_path = MP4_EXPORT_DIR / f"{clip_path.stem}_{sig_hash}.mp4"
    try:
        if out_path.is_file() and out_path.stat().st_mtime >= clip_path.stat().st_mtime and out_path.stat().st_size > 1024:
            return True, out_path
    except OSError:
        pass

    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    if fc:
        cmd = [
            ffmpeg_exe, "-nostdin", "-y", "-i", str(clip_path),
            "-filter_complex", fc, "-map", "0:v:0", "-map", "[aout]",
            "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", str(out_path),
        ]
        try:
            proc = subprocess.run(cmd, capture_output=True, text=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=180)
            if proc.returncode == 0 and out_path.is_file() and out_path.stat().st_size > 1024:
                return True, out_path
        except Exception:
            pass

    for audio_args in (["-c", "copy"], ["-c:v", "copy", "-c:a", "aac", "-b:a", "192k"]):
        cmd = [
            ffmpeg_exe,
            "-nostdin",
            "-y",
            "-i",
            str(clip_path),
            "-map",
            "0:v:0",
            "-map",
            "0:a?",
            *audio_args,
            "-movflags",
            "+faststart",
            str(out_path),
        ]
        try:
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                creationflags=subprocess.CREATE_NO_WINDOW,
                timeout=120,
            )
            if proc.returncode == 0 and out_path.is_file() and out_path.stat().st_size > 1024:
                return True, out_path
        except Exception:
            pass
    if out_path.is_file():
        out_path.unlink(missing_ok=True)
    return False, "Failed to prepare MP4"


def copy_file_to_clipboard(file_path: Path) -> bool:
    """Copy a file (CF_HDROP) to the Windows clipboard for instant Ctrl+V in Discord."""
    try:
        class DROPFILES(ctypes.Structure):
            _fields_ = [
                ("pFiles", wt.DWORD),
                ("pt", wt.POINT),
                ("fNC", wt.BOOL),
                ("fWide", wt.BOOL),
            ]

        path_str = str(file_path.resolve()) + "\0\0"
        path_bytes = path_str.encode("utf-16le")
        df = DROPFILES()
        df.pFiles = ctypes.sizeof(DROPFILES)
        df.fWide = True

        total_size = ctypes.sizeof(DROPFILES) + len(path_bytes)
        kernel32 = ctypes.windll.kernel32
        user32 = ctypes.windll.user32
        kernel32.GlobalAlloc.restype = wt.HGLOBAL
        kernel32.GlobalLock.argtypes = [wt.HGLOBAL]
        kernel32.GlobalLock.restype = ctypes.c_void_p
        kernel32.GlobalUnlock.argtypes = [wt.HGLOBAL]
        user32.SetClipboardData.argtypes = [wt.UINT, wt.HANDLE]

        h_global = kernel32.GlobalAlloc(0x0042, total_size)
        if not h_global:
            return False
        ptr = kernel32.GlobalLock(h_global)
        ctypes.memmove(ptr, ctypes.byref(df), ctypes.sizeof(DROPFILES))
        ctypes.memmove(ptr + ctypes.sizeof(DROPFILES), path_bytes, len(path_bytes))
        kernel32.GlobalUnlock(h_global)

        if user32.OpenClipboard(None):
            user32.EmptyClipboard()
            user32.SetClipboardData(15, h_global)  # CF_HDROP = 15
            user32.CloseClipboard()
            return True
        return False
    except Exception:
        return False


def wait_and_organize_clip(raw_path: str, clips_dir: str, game_name: str) -> Path | None:
    """Wait for OBS to finish writing & unlocking the clip, detect the real game, rename clearly, and move to <clips_dir>/<Game>/."""
    src = Path(raw_path)
    if not src.exists():
        for _ in range(25):
            time.sleep(0.2)
            if src.exists():
                break
        if not src.exists():
            return None

    for _ in range(75):
        if is_video_file_ready(src):
            break
        time.sleep(0.2)

    pretty = clean_game_name(game_name, src.name)
    if pretty == "Desktop":
        det_g, _ = detect_active_game()
        if det_g != "Desktop":
            pretty = det_g
    safe_game = "".join(c for c in pretty if c not in '\\/:*?"<>|').strip() or "Desktop"

    # Normalize stem cleanly: strip ugly prefixes like 'pythonw - ', 'python - ', 'obs64 - '
    stem_clean = re.sub(r"^(?:pythonw|python|obs64|obs32|clipvault|smc)\s*[-•]\s*", "", src.stem, flags=re.IGNORECASE).strip()
    if stem_clean.lower().startswith("replay "):
        stem_clean = stem_clean[7:].strip()
    _m = re.match(r"^(.+?)\s*[-\u2022]\s*(\d{4}-\d{2}-\d{2}.*)$", stem_clean)
    if _m and _m.group(1).strip().lower() != pretty.lower() and clean_game_name(_m.group(1).strip()) == "Desktop":
        stem_clean = _m.group(2).strip()  # "claude - 2026-..." -> "2026-..." (a program name is not a game name)

    if stem_clean.lower().startswith(safe_game.lower()):
        new_name = f"{stem_clean}{src.suffix}"
    else:
        new_name = f"{safe_game} - {stem_clean or int(time.time())}{src.suffix}"

    target_dir = Path(clips_dir) / safe_game
    target_dir.mkdir(parents=True, exist_ok=True)
    dest = target_dir / new_name

    if src.resolve() == dest.resolve():
        return dest

    if dest.exists():
        dest = target_dir / f"{Path(new_name).stem}_{int(time.time())}{src.suffix}"

    try:
        shutil.move(str(src), str(dest))
        return dest
    except Exception:
        return src


def extract_audio_waveform(clip_path: Path, bins: int = 120, audio_index: int | None = None) -> list[float]:
    """Extract normalized RMS peaks (0.0..1.0) for a single track or combined mix of all tracks, cached to disk."""
    if not clip_path.is_file():
        return []
    WAVEFORM_DIR.mkdir(parents=True, exist_ok=True)
    try:
        mtime = int(clip_path.stat().st_mtime)
    except OSError:
        mtime = 0
    tag = "mix" if audio_index is None else str(audio_index)
    key = hashlib.md5(f"{clip_path}|{mtime}|{bins}|a{tag}|v4".encode("utf-8")).hexdigest()
    cache_file = WAVEFORM_DIR / f"{key}.json"
    if cache_file.is_file():
        try:
            data = json.loads(cache_file.read_text(encoding="utf-8"))
            if isinstance(data, list) and data:
                return [float(x) for x in data]
        except Exception:
            pass

    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    try:
        map_args: list[str]
        if audio_index is None:
            tracks = inspect_audio_tracks(clip_path)
            if len(tracks) > 1:
                ins = "".join(f"[0:a:{i}]" for i in range(len(tracks)))
                map_args = [
                    "-filter_complex",
                    f"{ins}amix=inputs={len(tracks)}:duration=longest:normalize=0[aout]",
                    "-map",
                    "[aout]",
                ]
            else:
                map_args = ["-map", "0:a:0?"]
        else:
            map_args = ["-map", f"0:a:{audio_index}?"]

        proc = subprocess.run(
            [
                ffmpeg_exe,
                "-nostdin",
                "-v",
                "error",
                "-i",
                str(clip_path),
                *map_args,
                "-ac",
                "1",
                "-ar",
                "4000",
                "-f",
                "s16le",
                "-",
            ],
            capture_output=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
            timeout=20,
        )
        raw = proc.stdout
        if not raw or len(raw) < 4:
            return []
        import numpy as np

        samples = np.frombuffer(raw[: len(raw) - (len(raw) % 2)], dtype=np.int16).astype(np.float32)
        if samples.size == 0:
            return []
        samples = np.abs(samples) / 32768.0
        chunk = max(1, samples.size // bins)
        trimmed = samples[: chunk * bins] if samples.size >= bins else np.pad(samples, (0, bins - samples.size))
        actual_bins = min(bins, max(1, trimmed.size // max(1, trimmed.size // bins)))
        reshaped = trimmed[: (trimmed.size // actual_bins) * actual_bins].reshape(actual_bins, -1)
        rms = np.sqrt((reshaped ** 2).mean(axis=1))
        peaks = reshaped.max(axis=1)
        blended = 0.72 * rms + 0.28 * peaks
        ref_max = float(np.percentile(blended, 96)) if blended.size else 1.0
        if ref_max < 1e-5:
            ref_max = float(blended.max()) or 1.0
        scaled = np.clip(blended / ref_max, 0.0, 1.0)
        # Soft-knee curve keeps quiet voice clear without letting explosions crush other detail
        curved = np.power(scaled, 0.75)
        norm = [round(float(v), 3) for v in curved]
        try:
            cache_file.write_text(json.dumps(norm), encoding="utf-8")
        except Exception:
            pass
        return norm
    except Exception:
        return []


def extract_hover_scrub_frames(clip_path: Path, count: int = 8) -> list[Path]:
    """Extract lightweight 272x153 hover-scrub JPEG frames for card preview & timeline tooltip."""
    if not clip_path.is_file():
        return []
    try:
        mtime = int(clip_path.stat().st_mtime)
    except OSError:
        mtime = 0
    key = hashlib.md5(f"{clip_path}|{mtime}|{count}".encode("utf-8")).hexdigest()
    folder = SCRUB_DIR / key
    existing = sorted(folder.glob("f_*.jpg")) if folder.is_dir() else []
    if len(existing) >= max(3, count - 1):
        return existing

    folder.mkdir(parents=True, exist_ok=True)
    cap = cv2.VideoCapture(str(clip_path))
    out: list[Path] = []
    if cap.isOpened():
        total_frames = int(cap.get(cv2.CAP_PROP_FRAME_COUNT) or 0)
        if total_frames > 1:
            for idx in range(count):
                frac = (idx + 0.5) / count
                pos = min(total_frames - 1, max(0, int(frac * total_frames)))
                cap.set(cv2.CAP_PROP_POS_FRAMES, pos)
                ok, frame = cap.read()
                if ok and frame is not None:
                    resized = cv2.resize(frame, (272, 153), interpolation=cv2.INTER_AREA)
                    ok_e, buf = cv2.imencode(".jpg", resized, [cv2.IMWRITE_JPEG_QUALITY, 75])
                    if ok_e:
                        p = folder / f"f_{idx:02d}.jpg"
                        p.write_bytes(buf.tobytes())
                        out.append(p)
        cap.release()
    return out


def copy_image_to_clipboard(image_path: Path) -> bool:
    """Copy a PNG/JPG image as CF_DIB to Windows Clipboard so Ctrl+V pastes an image directly."""
    try:
        from PIL import Image
        import io

        with Image.open(image_path) as im:
            rgb = im.convert("RGB")
            buf = io.BytesIO()
            rgb.save(buf, "BMP")
            dib_data = buf.getvalue()[14:]  # Strip 14-byte BITMAPFILEHEADER for CF_DIB

        kernel32 = ctypes.windll.kernel32
        user32 = ctypes.windll.user32
        kernel32.GlobalAlloc.restype = wt.HGLOBAL
        kernel32.GlobalLock.argtypes = [wt.HGLOBAL]
        kernel32.GlobalLock.restype = ctypes.c_void_p
        kernel32.GlobalUnlock.argtypes = [wt.HGLOBAL]
        user32.SetClipboardData.argtypes = [wt.UINT, wt.HANDLE]

        h_global = kernel32.GlobalAlloc(0x0042, len(dib_data))
        if not h_global:
            return False
        ptr = kernel32.GlobalLock(h_global)
        ctypes.memmove(ptr, dib_data, len(dib_data))
        kernel32.GlobalUnlock(h_global)

        if user32.OpenClipboard(None):
            user32.EmptyClipboard()
            user32.SetClipboardData(8, h_global)  # CF_DIB = 8
            user32.CloseClipboard()
            return True
        return False
    except Exception:
        return False


def capture_video_frame(clip_path: Path, sec: float) -> tuple[bool, Path | str]:
    """Capture a full-res PNG frame at timestamp `sec` via FFmpeg and copy to Windows clipboard."""
    if not clip_path.is_file():
        return False, "Clip not found"
    SNAP_DIR.mkdir(parents=True, exist_ok=True)
    out = SNAP_DIR / f"{clip_path.stem}_snap_{int(sec * 10)}_{int(time.time())}.png"
    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    try:
        proc = subprocess.run(
            [
                ffmpeg_exe,
                "-nostdin",
                "-y",
                "-ss",
                f"{max(0.0, sec):.3f}",
                "-i",
                str(clip_path),
                "-frames:v",
                "1",
                str(out),
            ],
            capture_output=True,
            text=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
            timeout=20,
        )
        if proc.returncode == 0 and out.is_file() and out.stat().st_size > 512:
            copy_image_to_clipboard(out)
            return True, out
        return False, proc.stderr[-200:] if proc.stderr else "Frame capture failed"
    except Exception as exc:
        return False, str(exc)


def get_storage_breakdown(clips: list[ClipInfo]) -> list[tuple[str, int, int]]:
    """Aggregate (game, total_bytes, clip_count) sorted largest-first for Storage UI."""
    totals: dict[str, list[int]] = {}
    for c in clips:
        rec = totals.setdefault(c.game or "General", [0, 0])
        rec[0] += int(c.size_bytes)
        rec[1] += 1
    ranked = [(g, vals[0], vals[1]) for g, vals in totals.items()]
    ranked.sort(key=lambda item: item[1], reverse=True)
    return ranked


def merge_multiple_clips(clip_paths: list[Path], output_path: Path) -> tuple[bool, str]:
    """Merge multiple selected clips into a single seamless MP4 file."""
    valid = [p for p in clip_paths if p.is_file()]
    if len(valid) < 2:
        return False, "Select at least 2 clips to merge"
    import tempfile

    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)
        ts_files: list[Path] = []
        for idx, p in enumerate(valid):
            ts = td_path / f"m_{idx:03d}.ts"
            proc = subprocess.run(
                [
                    ffmpeg_exe, "-nostdin", "-y", "-i", str(p),
                    "-map", "0:v:0", "-map", "0:a?",
                    "-c:v", "copy", "-c:a", "aac", "-b:a", "192k",
                    "-f", "mpegts", str(ts),
                ],
                capture_output=True, text=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=180,
            )
            if proc.returncode == 0 and ts.is_file():
                ts_files.append(ts)
        if len(ts_files) == len(valid):
            lst = td_path / "list.txt"
            lst.write_text("\n".join(f"file '{t.as_posix()}'" for t in ts_files), encoding="utf-8")
            cat = subprocess.run(
                [
                    ffmpeg_exe, "-nostdin", "-y",
                    "-f", "concat", "-safe", "0", "-i", str(lst),
                    "-c", "copy", "-movflags", "+faststart", str(output_path),
                ],
                capture_output=True, text=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=300,
            )
            if cat.returncode == 0 and output_path.is_file() and output_path.stat().st_size > 1024:
                return True, str(output_path)
    return False, "Batch clip merge failed"

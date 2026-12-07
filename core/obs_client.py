"""OBS Studio process monitor + WebSocket v5 client using aiohttp."""

from __future__ import annotations

import asyncio
import base64
import ctypes
import ctypes.wintypes as wt
import hashlib
import json
import os
import re
import subprocess
import threading
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

import aiohttp
import psutil

from core.obs_engine import EMBEDDED_WS_PORT, EmbeddedOBSEngine, get_engine_exe


def _is_embedded_exe(exe_path: str) -> bool:
    emb = get_engine_exe()
    if emb is None or not exe_path:
        return False
    try:
        return Path(exe_path).resolve() == emb.resolve()
    except Exception:
        return False


def is_obs_process_running(mode: str = "external") -> bool:
    """Check whether external OBS (or embedded engine if mode=='embedded') is currently running."""
    try:
        for proc in psutil.process_iter(["name", "exe"]):
            name = (proc.info.get("name") or "").lower()
            if name not in ("obs64.exe", "obs32.exe"):
                continue
            is_emb = _is_embedded_exe(proc.info.get("exe") or "")
            if mode == "embedded" and is_emb:
                return True
            if mode != "embedded" and not is_emb:
                return True
    except Exception:
        pass
    return False


def enable_obs_websocket_in_config() -> tuple[bool, str]:
    """Enable OBS WebSocket in OBS config.json. Returns (immediate_ok, message)."""
    appdata = os.environ.get("APPDATA", "")
    ws_cfg = Path(appdata) / "obs-studio" / "plugin_config" / "obs-websocket" / "config.json"
    if not ws_cfg.parent.exists():
        return False, "OBS WebSocket config folder not found. Open OBS once first."

    data: dict = {}
    if ws_cfg.is_file():
        try:
            data = json.loads(ws_cfg.read_text(encoding="utf-8"))
        except Exception:
            data = {}

    data["server_enabled"] = True
    data.setdefault("server_port", 4455)
    try:
        ws_cfg.write_text(json.dumps(data, indent=4), encoding="utf-8")
    except Exception as exc:
        return False, str(exc)

    if is_obs_process_running():
        return (
            False,
            "OBS is currently open. Enable it in OBS: Tools → WebSocket Server Settings → Enable WebSocket server (or restart OBS).",
        )
    return True, "OBS WebSocket enabled! Launch OBS to connect."


@dataclass
class OBSStatus:
    obs_running: bool = False
    connected: bool = False
    is_recording: bool = False
    is_recording_paused: bool = False
    record_timecode: str = "00:00:00"
    is_replay_active: bool = False
    last_error: str = ""


class OBSWebSocketClient:
    """Background OBS WebSocket v5 client with process detection & auto-reconnect."""

    def __init__(
        self,
        host: str = "127.0.0.1",
        port: int = 4455,
        password: str = "",
        obs_path: str = "",
        mode: str = "embedded",
        embedded_ws_port: int = EMBEDDED_WS_PORT,
        clips_dir_fn: Callable[[], str] | None = None,
        follow_mouse_monitor: bool = False,
        on_status_change: Callable[[OBSStatus], None] | None = None,
    ) -> None:
        self.host = host
        self.port = port
        self.password = password
        self.obs_path = obs_path
        self.mode = mode if mode in ("embedded", "external") else "embedded"
        self.embedded_ws_port = int(embedded_ws_port or EMBEDDED_WS_PORT)
        self.clips_dir_fn = clips_dir_fn
        self.follow_mouse_monitor = bool(follow_mouse_monitor)
        self.on_status_change = on_status_change

        self.engine = EmbeddedOBSEngine()
        self._auto_launch_done = False
        self._auto_rb_started = False
        self._monitor_rects: list[tuple[int, int, int, int, str, str]] = []
        self._last_follow_monitor_id = ""
        self._display_input_name = ""
        self._last_mon_refresh = 0.0
        self.status = OBSStatus()
        self._ws: aiohttp.ClientWebSocketResponse | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._thread: threading.Thread | None = None
        self._stop_event = threading.Event()
        self._pending: dict[str, asyncio.Future] = {}

    def _current_clips_dir(self) -> str:
        if self.clips_dir_fn:
            try:
                return self.clips_dir_fn() or ""
            except Exception:
                pass
        return ""

    def _target_host(self) -> str:
        return "127.0.0.1" if self.mode == "embedded" else self.host

    def _target_port(self) -> int:
        return self.embedded_ws_port if self.mode == "embedded" else self.port

    def _target_password(self) -> str:
        return "" if self.mode == "embedded" else self.password

    def is_target_running(self) -> bool:
        if self.mode == "embedded":
            return self.engine.is_running()
        return is_obs_process_running("external")

    def update_connection(
        self,
        host: str,
        port: int,
        password: str,
        obs_path: str,
        mode: str | None = None,
        embedded_ws_port: int | None = None,
    ) -> None:
        new_mode = mode if mode in ("embedded", "external") else self.mode
        new_emb_port = int(embedded_ws_port or self.embedded_ws_port)
        changed = (
            host != self.host
            or port != self.port
            or password != self.password
            or new_mode != self.mode
            or new_emb_port != self.embedded_ws_port
        )
        prev_mode = self.mode
        self.host = host
        self.port = port
        self.password = password
        self.obs_path = obs_path
        self.mode = new_mode
        self.embedded_ws_port = new_emb_port

        if prev_mode == "embedded" and new_mode == "external":
            threading.Thread(target=self.engine.stop, daemon=True).start()
        elif new_mode == "embedded":
            self._auto_launch_done = False
            self._auto_rb_started = False

        if changed and self._loop and self._ws and not self._ws.closed:
            asyncio.run_coroutine_threadsafe(self._ws.close(), self._loop)

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop_event.clear()
        if self.mode == "embedded" and self.engine.is_available():
            self._auto_launch_done = True
            threading.Thread(
                target=lambda: self.engine.start(self._current_clips_dir(), ws_port=self.embedded_ws_port),
                daemon=True,
                name="OBS-EngineBoot",
            ).start()
        self._thread = threading.Thread(target=self._run_loop, daemon=True, name="OBS-WS")
        self._thread.start()

    def stop(self) -> None:
        self._stop_event.set()
        if self._loop and self._loop.is_running():
            try:
                self._loop.call_soon_threadsafe(self._loop.stop)
            except Exception:
                pass
        if self.mode == "embedded":
            self.engine.stop()

    def launch_obs(self) -> bool:
        if self.mode == "embedded":
            if not self.engine.is_available():
                return False
            ok, _ = self.engine.start(self._current_clips_dir(), ws_port=self.embedded_ws_port)
            return ok
        if is_obs_process_running("external"):
            return True
        if self.obs_path and Path(self.obs_path).is_file():
            subprocess.Popen(
                [self.obs_path],
                cwd=str(Path(self.obs_path).parent),
                creationflags=subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP,
            )
            return True
        return False

    def reveal_embedded_window(self) -> None:
        if self.mode == "embedded":
            self.engine.reveal_window()

    def _notify(self) -> None:
        if self.on_status_change:
            try:
                self.on_status_change(self.status)
            except Exception:
                pass

    def _run_loop(self) -> None:
        self._loop = asyncio.new_event_loop()
        asyncio.set_event_loop(self._loop)
        try:
            self._loop.run_until_complete(self._connection_manager())
        except Exception:
            pass
        finally:
            try:
                pending = asyncio.all_tasks(self._loop)
                for task in pending:
                    task.cancel()
                if pending:
                    self._loop.run_until_complete(asyncio.gather(*pending, return_exceptions=True))
            except Exception:
                pass
            self._loop.close()

    @staticmethod
    def _build_auth(password: str, salt: str, challenge: str) -> str:
        secret = base64.b64encode(
            hashlib.sha256((password + salt).encode("utf-8")).digest()
        ).decode("utf-8")
        return base64.b64encode(
            hashlib.sha256((secret + challenge).encode("utf-8")).digest()
        ).decode("utf-8")

    async def _connection_manager(self) -> None:
        while not self._stop_event.is_set():
            if self.mode == "embedded" and not self._auto_launch_done and self.engine.is_available():
                self._auto_launch_done = True
                self.engine.start(self._current_clips_dir(), ws_port=self.embedded_ws_port)

            running = self.is_target_running()
            self.status.obs_running = running

            if not running:
                self.status.connected = False
                self.status.is_recording = False
                self.status.is_replay_active = False
                self.status.last_error = ""
                self._notify()
                for _ in range(15):
                    if self._stop_event.is_set():
                        break
                    await asyncio.sleep(0.1)
                continue

            url = f"ws://{self._target_host()}:{self._target_port()}"
            try:
                timeout = aiohttp.ClientTimeout(total=3)
                async with aiohttp.ClientSession(timeout=timeout) as session:
                    async with session.ws_connect(url, heartbeat=15) as ws:
                        self._ws = ws
                        if await self._handshake(ws):
                            self.status.obs_running = True
                            self.status.connected = True
                            self.status.last_error = ""
                            recv_task = asyncio.create_task(self._receive_loop(ws))
                            try:
                                await self._refresh_initial_state()
                                self._notify()
                                await asyncio.gather(
                                    recv_task,
                                    self._poll_status_loop(),
                                )
                            finally:
                                if not recv_task.done():
                                    recv_task.cancel()
            except Exception as exc:
                self.status.obs_running = self.is_target_running()
                self.status.connected = False
                self.status.is_recording = False
                self.status.is_replay_active = False
                self.status.last_error = str(exc)
                self._notify()
            finally:
                self._ws = None
                for fut in list(self._pending.values()):
                    if not fut.done():
                        fut.cancel()
                self._pending.clear()

            for _ in range(25):
                if self._stop_event.is_set():
                    break
                await asyncio.sleep(0.1)

    async def _handshake(self, ws: aiohttp.ClientWebSocketResponse) -> bool:
        msg = await ws.receive_json(timeout=4)
        if msg.get("op") != 0:
            return False
        data = msg.get("d", {})
        identify_d: dict = {"rpcVersion": 1, "eventSubscriptions": 64 | 1}

        auth = data.get("authentication")
        if auth:
            pwd = self._target_password()
            if not pwd:
                self.status.last_error = "OBS WebSocket password required"
                return False
            identify_d["authentication"] = self._build_auth(
                pwd, auth["salt"], auth["challenge"]
            )

        await ws.send_json({"op": 1, "d": identify_d})
        resp = await ws.receive_json(timeout=4)
        return resp.get("op") == 2

    async def _receive_loop(self, ws: aiohttp.ClientWebSocketResponse) -> None:
        async for msg in ws:
            if msg.type == aiohttp.WSMsgType.TEXT:
                payload = json.loads(msg.data)
                op = payload.get("op")
                d = payload.get("d", {})
                if op == 7:
                    req_id = d.get("requestId")
                    fut = self._pending.pop(req_id, None)
                    if fut and not fut.done():
                        fut.set_result(d)
                elif op == 5:
                    self._handle_event(d.get("eventType", ""), d.get("eventData", {}))
            elif msg.type in (aiohttp.WSMsgType.CLOSE, aiohttp.WSMsgType.ERROR):
                break

    def _handle_event(self, event_type: str, event_data: dict) -> None:
        if event_type == "RecordStateChanged":
            self.status.is_recording = bool(event_data.get("outputActive", False))
            self._notify()
        elif event_type == "ReplayBufferStateChanged":
            self.status.is_replay_active = bool(event_data.get("outputActive", False))
            self._notify()

    def set_follow_mouse_monitor(self, enabled: bool) -> None:
        self.follow_mouse_monitor = bool(enabled)
        if not self.follow_mouse_monitor:
            self._last_follow_monitor_id = ""

    async def _refresh_monitor_rects(self) -> None:
        """Discover Display Capture source and each monitor's physical geometry from OBS."""
        import time

        inp_res = await self._request("GetInputList")
        disp_name = ""
        for inp in (inp_res or {}).get("inputs", []):
            if inp.get("inputKind") == "monitor_capture":
                disp_name = str(inp.get("inputName", ""))
                break
        if not disp_name:
            return
        self._display_input_name = disp_name

        props = await self._request(
            "GetInputPropertiesListPropertyItems",
            {"inputName": disp_name, "propertyName": "monitor_id"},
        )
        parsed: list[tuple[int, int, int, int, str, str]] = []
        pat = re.compile(r"(\d+)\s*x\s*(\d+)\s*@\s*(-?\d+)\s*,\s*(-?\d+)")
        for item in (props or {}).get("propertyItems", []):
            val = str(item.get("itemValue", ""))
            name = str(item.get("itemName", ""))
            if not item.get("itemEnabled", True) or not val or val == "DUMMY":
                continue
            m = pat.search(name)
            if m:
                w, h, x, y = int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4))
                parsed.append((x, y, x + w, y + h, val, name))
        if parsed:
            self._monitor_rects = parsed
        self._last_mon_refresh = time.monotonic()

    async def _sync_mouse_monitor_tick(self) -> None:
        import time

        if not self.follow_mouse_monitor or not self._ws or self._ws.closed:
            return
        if not self._monitor_rects or (time.monotonic() - self._last_mon_refresh) > 25.0:
            await self._refresh_monitor_rects()
        if not self._monitor_rects or not self._display_input_name:
            return

        pt = wt.POINT()
        if not ctypes.windll.user32.GetCursorPos(ctypes.byref(pt)):
            return

        target_id = ""
        for x0, y0, x1, y1, val, _name in self._monitor_rects:
            if x0 <= pt.x < x1 and y0 <= pt.y < y1:
                target_id = val
                break
        if not target_id:
            # Nearest-monitor fallback for mixed-DPI edges
            def _dist(r):
                dx = max(r[0] - pt.x, 0, pt.x - (r[2] - 1))
                dy = max(r[1] - pt.y, 0, pt.y - (r[3] - 1))
                return dx * dx + dy * dy
            target_id = min(self._monitor_rects, key=_dist)[4]

        if target_id and target_id != self._last_follow_monitor_id:
            self._last_follow_monitor_id = target_id
            await self._request(
                "SetInputSettings",
                {
                    "inputName": self._display_input_name,
                    "inputSettings": {"monitor_id": target_id},
                    "overlay": True,
                },
            )
            await self._center_display_capture_transform()

    async def _ensure_valid_display_monitor(self) -> None:
        """Guarantee Display Capture never sits on DUMMY (blank) even when Follow Mouse is off or OBS restarted."""
        self._last_follow_monitor_id = ""
        self._monitor_rects = []
        self._display_input_name = ""
        await self._refresh_monitor_rects()
        if not self._display_input_name or not self._monitor_rects:
            return
        cur = await self._request("GetInputSettings", {"inputName": self._display_input_name})
        cur_id = str((cur or {}).get("inputSettings", {}).get("monitor_id", "")).strip()
        valid_ids = {r[4] for r in self._monitor_rects}
        if not cur_id or cur_id == "DUMMY" or cur_id not in valid_ids:
            # Prefer primary monitor (listed first or labeled Primary), else first valid monitor
            target_id = next((r[4] for r in self._monitor_rects if "primary" in r[5].lower()), self._monitor_rects[0][4])
            await self._request(
                "SetInputSettings",
                {
                    "inputName": self._display_input_name,
                    "inputSettings": {"monitor_id": target_id},
                    "overlay": True,
                },
            )
            await self._center_display_capture_transform()
            self._last_follow_monitor_id = target_id
        else:
            self._last_follow_monitor_id = cur_id

    async def _center_display_capture_transform(self) -> None:
        """Keep Display Capture scaled-inner & dead-center on canvas even when monitor 2 is smaller."""
        if not self._display_input_name or not self._ws or self._ws.closed:
            return
        try:
            vs = await self._request("GetVideoSettings")
            cw = float((vs or {}).get("baseWidth") or 2560)
            ch = float((vs or {}).get("baseHeight") or 1440)
            cur = await self._request("GetCurrentProgramScene")
            scene_name = (cur or {}).get("currentProgramSceneName", "")
            if not scene_name:
                return
            sid_res = await self._request(
                "GetSceneItemId",
                {"sceneName": scene_name, "sourceName": self._display_input_name},
            )
            item_id = (sid_res or {}).get("sceneItemId")
            if item_id is None:
                return
            await self._request(
                "SetSceneItemTransform",
                {
                    "sceneName": scene_name,
                    "sceneItemId": int(item_id),
                    "sceneItemTransform": {
                        "positionX": 0.0,
                        "positionY": 0.0,
                        "alignment": 5,
                        "boundsType": "OBS_BOUNDS_SCALE_INNER",
                        "boundsAlignment": 0,
                        "boundsWidth": cw,
                        "boundsHeight": ch,
                    },
                },
            )
        except Exception:
            pass

    async def _sync_game_audio_target_tick(self) -> None:
        """On PCs using Process Audio Capture for Track 1 (Game Audio), point it to the active game."""
        try:
            from core.game_detector import detect_active_game

            _gname, win_spec = detect_active_game()
            if not win_spec or win_spec == getattr(self, "_last_game_audio_spec", ""):
                return
            inp_res = await self._request("GetInputSettings", {"inputName": "Game Audio"})
            if inp_res and inp_res.get("inputKind") == "wasapi_process_output_capture":
                self._last_game_audio_spec = win_spec
                await self._request(
                    "SetInputSettings",
                    {
                        "inputName": "Game Audio",
                        "inputSettings": {"window": win_spec, "priority": 2},
                        "overlay": True,
                    },
                )
        except Exception:
            pass

    async def _poll_status_loop(self) -> None:
        tick_i = 0
        while self._ws and not self._ws.closed and not self._stop_event.is_set():
            try:
                if self.follow_mouse_monitor:
                    await self._sync_mouse_monitor_tick()
                if tick_i % 5 == 0:
                    await self._sync_game_audio_target_tick()
                if not self.follow_mouse_monitor or tick_i % 4 == 0:
                    rec = await self._request("GetRecordStatus")
                    if rec:
                        self.status.is_recording = bool(rec.get("outputActive", False))
                        self.status.is_recording_paused = bool(rec.get("outputPaused", False))
                        self.status.record_timecode = str(rec.get("outputTimecode", "00:00:00"))[:8]
                    rep = await self._request("GetReplayBufferStatus")
                    if rep is not None:
                        self.status.is_replay_active = bool(rep.get("outputActive", False))
                    self._notify()
            except Exception:
                pass
            tick_i += 1
            await asyncio.sleep(0.35 if self.follow_mouse_monitor else 1.5)

    async def _refresh_initial_state(self) -> None:
        await self._ensure_valid_display_monitor()
        rec = await self._request("GetRecordStatus")
        if rec:
            self.status.is_recording = bool(rec.get("outputActive", False))
            self.status.is_recording_paused = bool(rec.get("outputPaused", False))
            self.status.record_timecode = str(rec.get("outputTimecode", "00:00:00"))[:8]
        rep = await self._request("GetReplayBufferStatus")
        if self.mode == "embedded" and (not rep or not rep.get("outputActive")) and not self._auto_rb_started:
            self._auto_rb_started = True
            await asyncio.sleep(0.8)
            await self._request("StartReplayBuffer")
            await asyncio.sleep(0.3)
            rep = await self._request("GetReplayBufferStatus")
        if rep is not None:
            self.status.is_replay_active = bool(rep.get("outputActive", False))

    async def _request(self, request_type: str, request_data: dict | None = None) -> dict | None:
        if not self._ws or self._ws.closed or not self._loop:
            return None
        req_id = str(uuid.uuid4())
        fut = self._loop.create_future()
        self._pending[req_id] = fut
        await self._ws.send_json(
            {
                "op": 6,
                "d": {
                    "requestType": request_type,
                    "requestId": req_id,
                    "requestData": request_data or {},
                },
            }
        )
        try:
            res = await asyncio.wait_for(fut, timeout=4.0)
            if res.get("requestStatus", {}).get("result"):
                return res.get("responseData", {})
        except Exception:
            self._pending.pop(req_id, None)
        return None

    def _fire(self, request_type: str) -> None:
        if self._loop and self.status.connected:
            asyncio.run_coroutine_threadsafe(self._request(request_type), self._loop)

    def toggle_record(self) -> None:
        self._fire("ToggleRecord")

    def toggle_replay_buffer(self) -> None:
        self._fire("ToggleReplayBuffer")

    def save_replay_buffer(self) -> None:
        self._fire("SaveReplayBuffer")

    def restart_obs(self) -> None:
        """Close running capture engine cleanly and relaunch so profile/INI changes take effect."""
        self._last_follow_monitor_id = ""
        self._monitor_rects = []
        self._auto_rb_started = False

        def worker() -> None:
            if self.mode == "embedded":
                self.engine.restart(self._current_clips_dir(), ws_port=self.embedded_ws_port)
                return
            for proc in psutil.process_iter(["name", "exe"]):
                if (proc.info.get("name") or "").lower() in ("obs64.exe", "obs32.exe"):
                    if _is_embedded_exe(proc.info.get("exe") or ""):
                        continue
                    try:
                        proc.terminate()
                        proc.wait(timeout=5)
                    except Exception:
                        pass
            self.launch_obs()

        threading.Thread(target=worker, daemon=True).start()

    _AUDIO_KINDS = {
        "wasapi_output_capture",
        "wasapi_input_capture",
        "wasapi_process_output_capture",
        "coreaudio_input_capture",
        "coreaudio_output_capture",
    }
    _VIDEO_KINDS = {
        "monitor_capture",
        "game_capture",
        "window_capture",
        "dshow_input",
        "image_source",
        "color_source",
    }

    def fetch_audio_inputs(self, callback: Callable[[list[dict]], None]) -> None:
        """Fetch ONLY real OBS audio inputs with live volume multiplier and mute state."""
        if not self._loop or not self.status.connected:
            callback([])
            return

        async def _task() -> None:
            res = await self._request("GetInputList")
            items: list[dict] = []
            for inp in (res or {}).get("inputs", []):
                name = str(inp.get("inputName", ""))
                kind = str(inp.get("inputKind", ""))
                if kind not in self._AUDIO_KINDS:
                    continue
                vol = await self._request("GetInputVolume", {"inputName": name})
                if vol is None:
                    continue
                mute = await self._request("GetInputMute", {"inputName": name})
                items.append(
                    {
                        "name": name,
                        "kind": kind,
                        "volume_mul": float(vol.get("inputVolumeMul", 1.0)),
                        "muted": bool((mute or {}).get("inputMuted", False)),
                    }
                )
            callback(items)

        asyncio.run_coroutine_threadsafe(_task(), self._loop)

    def set_input_volume(self, input_name: str, volume_mul: float) -> None:
        if self._loop and self.status.connected:
            mul = max(0.0, min(1.0, float(volume_mul)))
            asyncio.run_coroutine_threadsafe(
                self._request("SetInputVolume", {"inputName": input_name, "inputVolumeMul": mul}),
                self._loop,
            )

    def set_input_mute(self, input_name: str, muted: bool) -> None:
        if self._loop and self.status.connected:
            asyncio.run_coroutine_threadsafe(
                self._request("SetInputMute", {"inputName": input_name, "inputMuted": bool(muted)}),
                self._loop,
            )

    def fetch_scene_sources(self, callback: Callable[[str, list[dict]], None]) -> None:
        """Fetch current scene name and its sources (Game Capture, Display Capture, etc.)."""
        if not self._loop or not self.status.connected:
            callback("", [])
            return

        async def _task() -> None:
            cur = await self._request("GetCurrentProgramScene")
            scene_name = (cur or {}).get("currentProgramSceneName", "")
            sources: list[dict] = []
            if scene_name:
                lst = await self._request("GetSceneItemList", {"sceneName": scene_name})
                for item in (lst or {}).get("sceneItems", []):
                    kind = str(item.get("inputKind", item.get("sourceType", "")))
                    if kind in self._AUDIO_KINDS:
                        continue
                    sources.append(
                        {
                            "id": int(item.get("sceneItemId", 0)),
                            "name": str(item.get("sourceName", "")),
                            "kind": kind,
                            "enabled": bool(item.get("sceneItemEnabled", True)),
                        }
                    )
            callback(scene_name, sources)

        asyncio.run_coroutine_threadsafe(_task(), self._loop)

    def set_scene_item_enabled(self, scene_name: str, item_id: int, enabled: bool) -> None:
        if self._loop and self.status.connected and scene_name:
            asyncio.run_coroutine_threadsafe(
                self._request(
                    "SetSceneItemEnabled",
                    {
                        "sceneName": scene_name,
                        "sceneItemId": int(item_id),
                        "sceneItemEnabled": bool(enabled),
                    },
                ),
                self._loop,
            )

    def set_capture_source_mode(self, capture_mode: str) -> None:
        """Live-switch Display Capture / Game Capture visibility in the current OBS scene."""
        if not self._loop or not self.status.connected:
            return
        want_display = capture_mode in ("screen", "auto")
        want_game = capture_mode in ("game", "auto")

        async def _task() -> None:
            cur = await self._request("GetCurrentProgramScene")
            scene_name = (cur or {}).get("currentProgramSceneName", "")
            if not scene_name:
                return
            lst = await self._request("GetSceneItemList", {"sceneName": scene_name})
            for item in (lst or {}).get("sceneItems", []):
                kind = str(item.get("inputKind", item.get("sourceType", "")))
                iid = int(item.get("sceneItemId", 0))
                if kind == "monitor_capture":
                    await self._request(
                        "SetSceneItemEnabled",
                        {"sceneName": scene_name, "sceneItemId": iid, "sceneItemEnabled": want_display},
                    )
                    if want_display:
                        await self._center_display_capture_transform()
                elif kind == "game_capture":
                    await self._request(
                        "SetSceneItemEnabled",
                        {"sceneName": scene_name, "sceneItemId": iid, "sceneItemEnabled": want_game},
                    )

        asyncio.run_coroutine_threadsafe(_task(), self._loop)

    def set_video_settings_live(self, width: int, height: int, fps: int) -> None:
        if self._loop and self.status.connected:
            async def _task() -> None:
                await self._request(
                    "SetVideoSettings",
                    {
                        "fpsNumerator": int(fps),
                        "fpsDenominator": 1,
                        "baseWidth": int(width),
                        "baseHeight": int(height),
                        "outputWidth": int(width),
                        "outputHeight": int(height),
                    },
                )
                await self._center_display_capture_transform()

            asyncio.run_coroutine_threadsafe(_task(), self._loop)

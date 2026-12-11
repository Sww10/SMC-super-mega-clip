"""Settings: one place for everything the user can change, grouped in five tabs.

Every change is saved the moment it is made (no Save button). The Capture page only holds
recording quality and live audio levels, so nothing is duplicated between the two pages.
"""

from __future__ import annotations

import os
import threading
from tkinter import filedialog
from typing import TYPE_CHECKING

import customtkinter as ctk

from config import DATA_DIR, save_config
from core.library_scan import find_clip_folders
from core.win_integration import (
    is_explorer_open_with_registered,
    open_windows_default_apps_settings,
    register_explorer_open_with,
    unregister_explorer_open_with,
)
from ui.apple_theme import HotkeyRecorder, SegmentedPillBar, iOSSwitch
from ui.themes import BASELINE, THEMES

if TYPE_CHECKING:  # pragma: no cover
    from ui.overlay_app import ClipVaultApp

TABS = ["Recording", "Microphone", "Library", "General", "About"]
_PRESET_TIMES = ["0:15", "0:30", "1:00", "1:30", "2:00", "3:00", "5:00", "10:00"]


def parse_mmss(text: str) -> int | None:
    t = (text or "").strip().replace(".", ":")
    if not t:
        return None
    try:
        if ":" in t:
            parts = [int(float(x)) for x in t.split(":")]
            if len(parts) == 2:
                return parts[0] * 60 + parts[1]
            if len(parts) == 3:
                return parts[0] * 3600 + parts[1] * 60 + parts[2]
            return None
        return int(float(t))
    except ValueError:
        return None


def fmt_mmss(sec: int) -> str:
    m, s = divmod(int(sec), 60)
    return f"{m}:{s:02d}"


def build_settings_page(app: "ClipVaultApp", parent: ctk.CTkFrame) -> ctk.CTkFrame:
    cfg = app.cfg
    frame = ctk.CTkFrame(parent, fg_color="transparent")

    # ------------------------------------------------------------------ header + tabs
    top = ctk.CTkFrame(frame, fg_color="#242424", height=54, corner_radius=0)
    top.pack(fill="x")
    top.pack_propagate(False)
    ctk.CTkLabel(top, text="Settings", font=("Segoe UI", 15, "bold"), text_color="#FFFFFF").pack(
        side="left", padx=16
    )
    ctk.CTkButton(
        top, text="‹", width=30, height=30, fg_color="transparent", hover_color="#3A3A3A",
        font=("Segoe UI", 16), command=app._close_drawer,
    ).pack(side="right", padx=10)
    ctk.CTkLabel(top, text="Changes are saved automatically", font=("Segoe UI", 10), text_color="#8E92A0").pack(
        side="right", padx=6
    )

    tab_row = ctk.CTkFrame(frame, fg_color="transparent")
    tab_row.pack(fill="x", padx=14, pady=(10, 0))
    body = ctk.CTkFrame(frame, fg_color="transparent")
    body.pack(fill="both", expand=True)

    pages: dict[str, ctk.CTkScrollableFrame] = {}
    for name in TABS:
        sc = ctk.CTkScrollableFrame(body, fg_color="transparent")
        app._install_smooth_scroll(sc, pixels_per_notch=95)
        pages[name] = sc
    state = {"tab": ""}

    def show_tab(name: str) -> None:
        if state["tab"] == name:
            return
        if state["tab"]:
            pages[state["tab"]].pack_forget()
        state["tab"] = name
        pages[name].pack(fill="both", expand=True, padx=14, pady=10)
        if name == "Microphone":
            _poll_mic_live()

    tabs = SegmentedPillBar(tab_row, options=TABS, initial=TABS[0], on_change=show_tab, height=32)
    tabs.pack(side="left")

    # ------------------------------------------------------------------ small builders
    def card(page: str, title: str, hint: str = "") -> ctk.CTkFrame:
        box = ctk.CTkFrame(pages[page], fg_color="#212121", corner_radius=10)
        box.pack(fill="x", pady=(0, 12))
        ctk.CTkLabel(box, text=title, font=("Segoe UI", 13, "bold"), text_color="#F5F5F7", anchor="w").pack(
            fill="x", padx=16, pady=(12, 0 if hint else 8)
        )
        if hint:
            ctk.CTkLabel(
                box, text=hint, font=("Segoe UI", 11), text_color="#9A9AA5", anchor="w", justify="left",
                wraplength=760,
            ).pack(fill="x", padx=16, pady=(2, 8))
        return box

    def toggle(parent, text: str, hint: str, value: bool, command) -> ctk.BooleanVar:
        var = ctk.BooleanVar(value=bool(value))
        row = ctk.CTkFrame(parent, fg_color="transparent")
        row.pack(fill="x", padx=16, pady=(2, 6))
        iOSSwitch(row, text=text, variable=var, command=command).pack(anchor="w")
        if hint:
            ctk.CTkLabel(
                row, text=hint, font=("Segoe UI", 10), text_color="#8E92A0", anchor="w", justify="left",
                wraplength=720,
            ).pack(fill="x", padx=(52, 0))
        return var

    def hk_row(parent, label: str, initial: str, on_change) -> HotkeyRecorder:
        row = ctk.CTkFrame(parent, fg_color="transparent")
        row.pack(fill="x", padx=16, pady=4)
        ctk.CTkLabel(row, text=label, width=190, anchor="w", font=("Segoe UI", 12)).pack(side="left")
        rec = HotkeyRecorder(
            row, initial=initial or "", width=230, height=30, on_change=on_change,
            on_listen_start=app.hotkeys.pause, on_listen_end=app.hotkeys.resume,
        )
        rec.pack(side="left", padx=4)
        return rec

    # ================================================================== RECORDING
    cap = card("Recording", "What to record", "Smart Auto records the game when one is open, and your screen otherwise.")
    mode_map = {"screen": "Full Screen", "game": "Game Only", "auto": "Smart Auto"}
    app._cap_mode_choice = mode_map.get(getattr(cfg, "capture_mode", "auto"), "Smart Auto")

    def on_cap_mode(val: str) -> None:
        app._cap_mode_choice = val
        rev = {"Full Screen": "screen", "Game Only": "game", "Smart Auto": "auto"}
        cfg.capture_mode = rev.get(val, "auto")
        save_config(cfg)
        try:
            app.obs.set_capture_source_mode(cfg.capture_mode)
            from core.obs_config import apply_capture_source_mode

            apply_capture_source_mode(cfg.capture_mode, mode="embedded")
        except Exception:
            pass

    app._cap_mode_bar = SegmentedPillBar(
        cap, options=["Smart Auto", "Full Screen", "Game Only"], initial=app._cap_mode_choice,
        on_change=on_cap_mode, height=32,
    )
    app._cap_mode_bar.pack(anchor="w", padx=16, pady=(0, 12))

    slots_card = card(
        "Recording",
        "Instant Replay: save the last…",
        "Each button saves the last part of your play when you press its key. "
        "For example 1:00 and 1:10 and 5:00 on three different keys. Up to 5.",
    )
    slots_box = ctk.CTkFrame(slots_card, fg_color="transparent")
    slots_box.pack(fill="x")
    slots_info = ctk.CTkLabel(
        slots_card, text="", font=("Segoe UI", 10), text_color="#8E92A0", anchor="w", justify="left", wraplength=760
    )
    slots_info.pack(fill="x", padx=16, pady=(4, 0))
    add_btn = ctk.CTkButton(
        slots_card, text="+  Add another button", width=180, height=30, fg_color="#2A2A31", hover_color="#3A3A44",
        font=("Segoe UI", 11, "bold"), command=lambda: _add_slot(),
    )
    add_btn.pack(anchor="w", padx=16, pady=(8, 14))

    def _slots_changed(rebuild: bool = False) -> None:
        cfg.replay_slots = app._replay_slots()
        first = app._primary_slot()
        cfg.hotkey_replay = first.get("hotkey", "")
        save_config(cfg)
        app._refresh_replay_row()
        app._sync_replay_buffer_length(restart=True)
        app._register_hotkeys()
        app._refresh_status_bar()
        _update_slots_info()
        if rebuild:
            _render_slots()

    def _update_slots_info() -> None:
        need = max(int(s["seconds"]) for s in app._enabled_slots())
        try:
            from core.obs_config import read_obs_settings_summary

            kbps = int(read_obs_settings_summary(mode=cfg.obs_mode).get("bitrate", 10000))
        except Exception:
            kbps = 10000
        mb = (kbps + 700) * need / 8 / 1024
        slots_info.configure(
            text=f"SMC keeps the last {fmt_mmss(need)} in memory (about {mb:.0f} MB of RAM) so every button above is ready."
        )
        add_btn.configure(state="normal" if len(app._replay_slots()) < 5 else "disabled")

    def _add_slot() -> None:
        slots = app._replay_slots()
        if len(slots) >= 5:
            return
        slots.append({"seconds": 120, "hotkey": "", "enabled": True})
        _slots_changed(rebuild=True)

    def _render_slots() -> None:
        for c in slots_box.winfo_children():
            c.destroy()
        slots = app._replay_slots()
        for idx, slot in enumerate(slots):
            row = ctk.CTkFrame(slots_box, fg_color="#1A1A1D", corner_radius=8)
            row.pack(fill="x", padx=16, pady=4)

            en_var = ctk.BooleanVar(value=bool(slot.get("enabled", True)))

            def on_en(i=idx, v=en_var) -> None:
                app._replay_slots()[i]["enabled"] = bool(v.get())
                if not any(s.get("enabled") for s in app._replay_slots()):
                    app._replay_slots()[i]["enabled"] = True
                    v.set(True)
                _slots_changed()

            iOSSwitch(row, text="", variable=en_var, command=on_en).pack(side="left", padx=(12, 6), pady=10)
            ctk.CTkLabel(row, text=f"Button {idx + 1}", width=70, anchor="w", font=("Segoe UI", 12, "bold")).pack(
                side="left"
            )
            ctk.CTkLabel(row, text="Save last", font=("Segoe UI", 11), text_color="#A1A1AA").pack(side="left", padx=(8, 4))

            ent = ctk.CTkEntry(row, width=70, height=30, justify="center", fg_color="#171717", border_color="#353535")
            ent.insert(0, fmt_mmss(slot["seconds"]))
            ent.pack(side="left", padx=2)

            def commit(i=idx, e=ent) -> None:
                sec = parse_mmss(e.get())
                if sec is None or sec < 5 or sec > 3600:
                    app.toast.show("Replay length", "Use minutes:seconds, like 1:10 (5 seconds to 60 minutes)")
                    e.delete(0, "end")
                    e.insert(0, fmt_mmss(app._replay_slots()[i]["seconds"]))
                    return
                if sec != app._replay_slots()[i]["seconds"]:
                    app._replay_slots()[i]["seconds"] = sec
                    e.delete(0, "end")
                    e.insert(0, fmt_mmss(sec))
                    _slots_changed()

            ent.bind("<Return>", lambda _e, c=commit: c())
            ent.bind("<FocusOut>", lambda _e, c=commit: c())

            def quick(val: str, e=ent, c=commit) -> None:
                e.delete(0, "end")
                e.insert(0, val)
                c()

            ctk.CTkOptionMenu(
                row, values=_PRESET_TIMES, width=34, height=30, dynamic_resizing=False, fg_color="#2E2E34",
                button_color="#2E2E34", button_hover_color="#3A3A44", command=quick, anchor="center",
            ).pack(side="left", padx=(2, 10))
            ctk.CTkLabel(row, text="min:sec", font=("Segoe UI", 10), text_color="#6F7280").pack(side="left")

            is_primary = bool(slot.get("primary")) and bool(slot.get("enabled", True))

            def make_primary(i=idx) -> None:
                sl = app._replay_slots()
                if not sl[i].get("enabled", True):
                    sl[i]["enabled"] = True
                for j, x in enumerate(sl):
                    x["primary"] = j == i
                _slots_changed(rebuild=True)

            ctk.CTkButton(
                row, text="\u2605 Primary" if is_primary else "\u2606 Make primary", width=104, height=26, corner_radius=13,
                fg_color=BASELINE["accent_soft"] if is_primary else "transparent",
                hover_color=BASELINE["accent_soft"], text_color=BASELINE["accent"] if is_primary else "#8E92A0",
                font=("Segoe UI", 10, "bold"), command=make_primary,
            ).pack(side="left", padx=(14, 0))

            def on_hk(hk: str, i=idx) -> None:
                hk = (hk or "").strip().lower()
                clash = app._hotkey_in_use(hk, skip=("slot", i)) if hk else ""
                if clash:
                    app.toast.show("Key already used", f"{hk.upper()} is already used for {clash}")
                    _render_slots()
                    return
                app._replay_slots()[i]["hotkey"] = hk
                _slots_changed()

            rec = HotkeyRecorder(
                row, initial=slot.get("hotkey", ""), width=170, height=30, on_change=on_hk,
                on_listen_start=app.hotkeys.pause, on_listen_end=app.hotkeys.resume,
            )
            rec.pack(side="right", padx=(6, 12), pady=8)

            def remove(i=idx) -> None:
                sl = app._replay_slots()
                if len(sl) > 1:
                    sl.pop(i)
                    _slots_changed(rebuild=True)

            ctk.CTkButton(
                row, text="✕", width=30, height=30, fg_color="transparent", hover_color="#3A2020",
                text_color="#C99", command=remove, state="normal" if len(slots) > 1 else "disabled",
            ).pack(side="right")
        _update_slots_info()

    _render_slots()

    keys = card("Recording", "Other shortcuts")

    def on_other_hk(_hk: str = "") -> None:
        app._auto_save_hotkeys_from_ui()

    app._ent_hk_overlay = hk_row(keys, "Open / close SMC", cfg.hotkey_overlay, on_other_hk)
    app._ent_hk_record = hk_row(keys, "Start / stop recording", getattr(cfg, "hotkey_record", "alt+r"), on_other_hk)
    app._ent_hk_reptog = hk_row(keys, "Replay on / off", getattr(cfg, "hotkey_replay_toggle", ""), on_other_hk)
    app._ent_hk_marker = hk_row(keys, "★ Mark a highlight", getattr(cfg, "hotkey_marker", "alt+m"), on_other_hk)
    ctk.CTkFrame(keys, height=8, fg_color="transparent").pack()

    qcard = card("Recording", "Video quality")
    app._quality_summary_lbl = ctk.CTkLabel(
        qcard, text="", font=("Segoe UI", 12), text_color="#D4D4D8", anchor="w", justify="left"
    )
    app._quality_summary_lbl.pack(fill="x", padx=16, pady=(0, 6))
    ctk.CTkButton(
        qcard, text="Change quality…", width=150, height=32, fg_color="#2A2A31", hover_color="#3A3A44",
        font=("Segoe UI", 11, "bold"), command=lambda: app._open_drawer("obs_mixer"),
    ).pack(anchor="w", padx=16, pady=(0, 14))
    app._refresh_quality_summary()

    # ================================================================== MICROPHONE
    dev_card = card(
        "Microphone",
        "Which microphone?",
        "Pick the microphone that goes into your clips. Plugged in a new one? Press Refresh.",
    )
    from ui.dropdown import ThemedDropdown
    _DEFAULT_LBL = "System default"
    _OFF_LBL = "Off (no microphone)"
    _mic_map: dict[str, str] = {}
    app._var_mic_dev = ctk.StringVar(value=_DEFAULT_LBL)
    mic_dd = ThemedDropdown(dev_card, app._var_mic_dev, [_DEFAULT_LBL], width=380, height=36)
    mic_dd.pack(anchor="w", padx=16, pady=(0, 6))

    def _label_for(dev_id: str) -> str:
        if dev_id in ("", "default"):
            return _DEFAULT_LBL
        if dev_id == "off":
            return _OFF_LBL
        for lbl, i in _mic_map.items():
            if i == dev_id:
                return lbl
        return "Unavailable microphone"

    def _fill_mics(devs: list[tuple[str, str]]) -> None:
        _mic_map.clear()
        names = [_DEFAULT_LBL]
        for dev_id, name in devs:
            lbl, n = name, 2
            while lbl in _mic_map:
                lbl, n = f"{name} ({n})", n + 1
            _mic_map[lbl] = dev_id
            names.append(lbl)
        names.append(_OFF_LBL)
        mic_dd._values = names
        try:
            app._var_mic_dev.set(_label_for(str(getattr(cfg, "audio_mic_device", "default") or "default")))
            mic_dd._refresh()
        except Exception:
            pass

    def _scan_mics() -> None:
        def work() -> None:
            from core.mic_devices import list_microphones
            devs = list_microphones()
            try:
                app.root.after(0, lambda: _fill_mics(devs))
            except Exception:
                pass
        threading.Thread(target=work, daemon=True).start()

    def _on_mic_pick(lbl: str) -> None:
        if lbl == _DEFAULT_LBL:
            val = "default"
        elif lbl == _OFF_LBL:
            val = "off"
        else:
            val = _mic_map.get(lbl, "")
            if not val:
                return
        cfg.audio_mic_device = val
        save_config(cfg)
        try:
            from core.audio_engine import get_controller
            get_controller().sync(force=True)
        except Exception:
            pass
        app.toast.show("Microphone", lbl, duration_ms=1600)

    mic_dd._cmd = _on_mic_pick
    ctk.CTkButton(
        dev_card, text="Refresh devices", width=140, height=30, fg_color=BASELINE["bg_elevated"],
        hover_color=BASELINE["bg_hover"], font=("Segoe UI", 11, "bold"), command=_scan_mics,
    ).pack(anchor="w", padx=16, pady=(0, 14))
    _fill_mics([])
    _scan_mics()

    mic = card(
        "Microphone",
        "When should your microphone be recorded?",
        "Only the microphone track is affected. Game, Discord and other apps are always recorded. "
        "Push-to-talk is useful in games like FiveM, so your clips only contain your voice when you hold the key.",
    )
    mode_labels = {"always": "Always on", "ptt": "Only while I hold a key"}
    rev_labels = {v: k for k, v in mode_labels.items()}

    def on_mic_mode(val: str) -> None:
        app._set_mic_mode(rev_labels.get(val, "always"))

    app._mic_mode_bar = SegmentedPillBar(
        mic, options=list(mode_labels.values()), initial=mode_labels.get(cfg.mic_mode, "Always on"),
        on_change=on_mic_mode, height=32,
    )
    app._mic_mode_bar.pack(anchor="w", padx=16, pady=(0, 10))

    def on_ptt(hk: str) -> None:
        hk = (hk or "").strip().lower()
        clash = app._hotkey_in_use(hk, skip=("ptt", 0)) if hk else ""
        if clash:
            app.toast.show("Key already used", f"{hk.upper()} is already used for {clash}")
            app._ent_hk_ptt.set(cfg.hotkey_mic_ptt)
            return
        cfg.hotkey_mic_ptt = hk
        save_config(cfg)
        app._refresh_status_bar()

    def on_mic_toggle_hk(hk: str) -> None:
        hk = (hk or "").strip().lower()
        clash = app._hotkey_in_use(hk, skip=("micmode", 0)) if hk else ""
        if clash:
            app.toast.show("Key already used", f"{hk.upper()} is already used for {clash}")
            app._ent_hk_micmode.set(cfg.hotkey_mic_mode)
            return
        cfg.hotkey_mic_mode = hk
        save_config(cfg)
        app._register_hotkeys()

    app._ent_hk_ptt = hk_row(mic, "Push-to-talk key (hold)", cfg.hotkey_mic_ptt, on_ptt)
    app._ent_hk_micmode = hk_row(mic, "Switch mode with a key", cfg.hotkey_mic_mode, on_mic_toggle_hk)
    live = ctk.CTkLabel(mic, text="", font=("Segoe UI", 12, "bold"), anchor="w")
    live.pack(fill="x", padx=16, pady=(8, 14))

    def _poll_mic_live() -> None:
        if state["tab"] != "Microphone":
            return
        try:
            if cfg.mic_mode == "ptt":
                if not (cfg.hotkey_mic_ptt or "").strip():
                    live.configure(text="Pick a push-to-talk key above.", text_color="#FBBF24")
                elif app._mic_gate.talking:
                    live.configure(text="●  Talking: your mic is being recorded", text_color="#A3E635")
                else:
                    live.configure(text="○  Silent: hold your key to test", text_color="#8E92A0")
            else:
                live.configure(text="Your microphone is always recorded.", text_color="#8E92A0")
            frame.after(120, _poll_mic_live)
        except Exception:
            pass

    noise = card("Microphone", "Noise")
    app._var_noise = toggle(
        noise,
        "Reduce keyboard and fan noise",
        "Off by default. It can make your voice sound a little processed, so turn it on only if you need it.",
        bool(cfg.mic_noise_suppression),
        lambda: _on_noise(),
    )
    ctk.CTkFrame(noise, height=6, fg_color="transparent").pack()

    def _on_noise() -> None:
        val = bool(app._var_noise.get())
        cfg.mic_noise_suppression = val
        save_config(cfg)
        app.obs.set_mic_noise_suppression(val)
        app.toast.show("Microphone", "Noise reduction on" if val else "Noise reduction off", duration_ms=1500)

    # ================================================================== LIBRARY
    main = card(
        "Library",
        "Where new clips are saved",
        "Everything you record with SMC goes into this folder, sorted by game.",
    )
    row = ctk.CTkFrame(main, fg_color="transparent")
    row.pack(fill="x", padx=16, pady=(0, 14))
    app._ent_clips = ctk.CTkEntry(row, height=32, fg_color="#171717", border_color="#353535")
    app._ent_clips.insert(0, cfg.clips_dir)
    app._ent_clips.pack(side="left", fill="x", expand=True, padx=(0, 6))

    def browse_main() -> None:
        app._modal_open = True
        chosen = filedialog.askdirectory(initialdir=app._ent_clips.get() or None)
        app._modal_open = False
        if chosen:
            app._ent_clips.delete(0, "end")
            app._ent_clips.insert(0, chosen)
            app._apply_clips_folder()

    ctk.CTkButton(row, text="Browse", width=76, height=32, fg_color="#2E2E34", command=browse_main).pack(side="left")
    ctk.CTkButton(
        row, text="Use this folder", width=120, height=32, fg_color="#76B900", hover_color="#5E9400",
        text_color="#0E1703", font=("Segoe UI", 11, "bold"), command=app._apply_clips_folder,
    ).pack(side="left", padx=(6, 0))

    more = card(
        "Library",
        "Clips you already have",
        "Add folders that contain old recordings (NVIDIA, Medal, OBS…). SMC shows them in your gallery. "
        "Your files stay where they are and are never moved.",
    )
    folders_box = ctk.CTkFrame(more, fg_color="transparent")
    folders_box.pack(fill="x")

    def render_folders() -> None:
        for c in folders_box.winfo_children():
            c.destroy()
        fl = list(cfg.library_folders or [])
        if not fl:
            ctk.CTkLabel(
                folders_box, text="No extra folders yet.", font=("Segoe UI", 11), text_color="#8E92A0", anchor="w"
            ).pack(fill="x", padx=16, pady=(0, 6))
        for path in fl:
            r = ctk.CTkFrame(folders_box, fg_color="#1A1A1D", corner_radius=8)
            r.pack(fill="x", padx=16, pady=3)
            ctk.CTkLabel(r, text=path, anchor="w", font=("Segoe UI", 11)).pack(
                side="left", fill="x", expand=True, padx=12, pady=7
            )
            ctk.CTkButton(
                r, text="Remove", width=70, height=26, fg_color="#2A1719", hover_color="#7F1D1D",
                text_color="#FCA5A5", font=("Segoe UI", 10, "bold"), command=lambda p=path: remove_folder(p),
            ).pack(side="right", padx=8)

    def add_folder(path: str) -> None:
        path = os.path.normpath(path)
        if path and path not in cfg.library_folders:
            cfg.library_folders.append(path)
            save_config(cfg)
        render_folders()

    def remove_folder(path: str) -> None:
        cfg.library_folders = [p for p in cfg.library_folders if p != path]
        save_config(cfg)
        render_folders()
        app.refresh_clips(force=True)

    def pick_folder() -> None:
        app._modal_open = True
        chosen = filedialog.askdirectory(title="Choose a folder with clips")
        app._modal_open = False
        if chosen:
            add_folder(chosen)
            app.refresh_clips(force=True)
            app.toast.show("Folder added", "Your clips will appear in the gallery", duration_ms=2000)

    btns = ctk.CTkFrame(more, fg_color="transparent")
    btns.pack(fill="x", padx=16, pady=(8, 4))
    ctk.CTkButton(
        btns, text="+  Add a folder", width=140, height=32, fg_color="#2A2A31", hover_color="#3A3A44",
        font=("Segoe UI", 11, "bold"), command=pick_folder,
    ).pack(side="left", padx=(0, 8))
    scan_btn = ctk.CTkButton(
        btns, text="🔍  Find clips on this PC", width=190, height=32, fg_color="#76B900", hover_color="#5E9400",
        text_color="#0E1703", font=("Segoe UI", 11, "bold"), command=lambda: start_scan(),
    )
    scan_btn.pack(side="left")
    scan_lbl = ctk.CTkLabel(more, text="", font=("Segoe UI", 11), text_color="#9A9AA5", anchor="w", justify="left")
    scan_lbl.pack(fill="x", padx=16, pady=(2, 0))
    results_box = ctk.CTkFrame(more, fg_color="transparent")
    results_box.pack(fill="x", pady=(0, 12))
    scan_state = {"running": False, "stop": False}

    def start_scan() -> None:
        if scan_state["running"]:
            scan_state["stop"] = True
            return
        scan_state.update(running=True, stop=False)
        scan_btn.configure(text="Stop searching")
        scan_lbl.configure(text="Searching your Videos, Desktop, Downloads and drives… (up to 40 seconds)")
        for c in results_box.winfo_children():
            c.destroy()

        def worker() -> None:
            res = find_clip_folders(stop=lambda: scan_state["stop"] or app._stopping)
            if not app._stopping:
                app._post_ui(lambda: show_results(res))

        threading.Thread(target=worker, daemon=True, name="LibraryScan").start()

    def show_results(res: list[dict]) -> None:
        scan_state.update(running=False, stop=False)
        scan_btn.configure(text="🔍  Find clips on this PC")
        known = {os.path.normcase(p) for p in cfg.library_folders} | {os.path.normcase(cfg.clips_dir)}
        res = [r for r in res if os.path.normcase(r["path"]) not in known]
        if not res:
            scan_lbl.configure(text="No other folders with clips were found.")
            return
        scan_lbl.configure(text=f"Found {len(res)} folder(s) with videos. Tick the ones that are game clips:")
        vars_: list[tuple[ctk.BooleanVar, dict]] = []
        for r in res[:25]:
            line = ctk.CTkFrame(results_box, fg_color="#1A1A1D", corner_radius=8)
            line.pack(fill="x", padx=16, pady=3)
            v = ctk.BooleanVar(value=False)
            vars_.append((v, r))
            ctk.CTkCheckBox(
                line, text=r["path"], variable=v, font=("Segoe UI", 11), checkbox_width=18, checkbox_height=18,
                fg_color="#76B900", hover_color="#5E9400",
            ).pack(side="left", padx=12, pady=7, fill="x", expand=True)
            gb = r["bytes"] / (1024 ** 3)
            ctk.CTkLabel(
                line, text=f"{r['count']} videos · {gb:.1f} GB", font=("Segoe UI", 10), text_color="#8E92A0"
            ).pack(side="right", padx=12)

        def add_checked() -> None:
            n = 0
            for v, r in vars_:
                if v.get():
                    add_folder(r["path"])
                    n += 1
            if n:
                app.refresh_clips(force=True)
                app.toast.show("Library updated", f"{n} folder(s) added", duration_ms=2000)
            for c in results_box.winfo_children():
                c.destroy()
            scan_lbl.configure(text="")

        ctk.CTkButton(
            results_box, text="Add the ticked folders", width=180, height=32, fg_color="#76B900",
            hover_color="#5E9400", text_color="#0E1703", font=("Segoe UI", 11, "bold"), command=add_checked,
        ).pack(anchor="w", padx=16, pady=(6, 0))

    render_folders()

    lib_opts = card("Library", "Organising")
    app._var_autosort = toggle(
        lib_opts, "Sort new clips into a folder per game", "", cfg.auto_sort_by_game, lambda: app._autosave_general()
    )
    app._var_manual_lib = toggle(
        lib_opts,
        "Only show clips I recorded or added myself",
        "Hides other videos found inside your clips folder.",
        getattr(cfg, "clips_import_mode", "") == "manual_only",
        lambda: app._autosave_general(),
    )
    ctk.CTkFrame(lib_opts, height=6, fg_color="transparent").pack()

    # ================================================================== GENERAL
    th = card("General", "Look")
    grid = ctk.CTkFrame(th, fg_color="transparent")
    grid.pack(fill="x", padx=12, pady=(0, 12))
    for c_idx in range(5):
        grid.grid_columnconfigure(c_idx, weight=1)
    app._theme_cards = {}
    for idx, (tid, tpal) in enumerate(THEMES.items()):
        r_idx, c_idx = divmod(idx, 5)
        is_cur = tid == app._theme["id"]
        btn = ctk.CTkButton(
            grid, text=f"●  {tpal['name']}", height=34, corner_radius=8, fg_color=tpal["bg_surface"],
            hover_color=tpal["bg_hover"], text_color=tpal["accent"], border_width=2 if is_cur else 1,
            border_color=tpal["accent"] if is_cur else tpal["border"], font=("Segoe UI", 10, "bold"),
            command=lambda t=tid: app._apply_theme(t),
        )
        btn.__dict__["_smc_skip"] = True  # the preview tile always shows ITS theme, never the active one
        btn.grid(row=r_idx, column=c_idx, padx=4, pady=4, sticky="ew")
        app._theme_cards[tid] = btn

    notif = card("General", "Notifications")
    app._var_toast = toggle(
        notif, "Show a pop-up when a clip is saved", "", cfg.toast_notifications, lambda: app._autosave_general()
    )
    app._var_ui_sounds = toggle(notif, "Play a sound when a clip is saved", "", cfg.ui_sounds, lambda: app._autosave_general())
    ctk.CTkFrame(notif, height=6, fg_color="transparent").pack()

    win = card("General", "Windows")
    app._var_startup = toggle(
        win,
        "Start SMC with Windows",
        "SMC starts quietly in the tray so your replay is ready as soon as you log in.",
        app._startup_enabled(),
        lambda: app._autosave_general(),
    )
    app._var_explorer_ctx = toggle(
        win,
        "Add “Play in SMC” to the right-click menu of videos",
        "",
        is_explorer_open_with_registered(),
        lambda: app._toggle_explorer_menu(),
    )
    dp = ctk.CTkFrame(win, fg_color="transparent")
    dp.pack(fill="x", padx=16, pady=(4, 14))
    ctk.CTkButton(
        dp, text="Make SMC my video player", width=210, height=34, fg_color="#76B900", hover_color="#5E9400",
        text_color="#0E1703", font=("Segoe UI", 11, "bold"), command=lambda: app._set_as_default_video_app(),
    ).pack(side="left")
    ctk.CTkLabel(
        dp,
        text="Windows will open its Default apps page. Choose SMC for .mp4 and .mkv.",
        font=("Segoe UI", 10), text_color="#8E92A0", wraplength=420, justify="left", anchor="w",
    ).pack(side="left", padx=12)

    priv = card("General", "Usage statistics")
    app._var_track = toggle(
        priv,
        "Track how long I use the PC and my games",
        "Stays on this computer. Used only for the Statistics page.",
        cfg.track_pc_time,
        lambda: app._autosave_general(),
    )
    ctk.CTkFrame(priv, height=6, fg_color="transparent").pack()
    app._var_follow_mouse = ctk.BooleanVar(value=bool(cfg.follow_mouse_monitor))

    # ================================================================== ABOUT
    ab = card("About", f"SMC {app.APP_VERSION_TEXT}")
    app._upd_status_lbl = ctk.CTkLabel(
        ab, text="SMC checks for updates by itself every few hours.", font=("Segoe UI", 11),
        text_color="#A1A1AA", anchor="w",
    )
    app._upd_status_lbl.pack(fill="x", padx=16, pady=(0, 6))
    ub = ctk.CTkFrame(ab, fg_color="transparent")
    ub.pack(fill="x", padx=16, pady=(0, 12))
    ctk.CTkButton(
        ub, text="Check for updates", width=160, height=32, fg_color="#76B900", hover_color="#5E9400",
        text_color="#0E1703", font=("Segoe UI", 11, "bold"), command=app._check_updates_manual,
    ).pack(side="left", padx=(0, 8))
    ctk.CTkButton(
        ub, text="Install an update file…", width=180, height=32, fg_color="#2A2A31", hover_color="#3A3A44",
        font=("Segoe UI", 11, "bold"), command=app._install_local_update_file,
    ).pack(side="left")

    tools = card("About", "Help")
    tb = ctk.CTkFrame(tools, fg_color="transparent")
    tb.pack(fill="x", padx=16, pady=(0, 12))
    for text, cmd in (
        ("Run the setup guide again", app.open_setup_wizard),
        ("Show the capture engine", app.obs.reveal_embedded_window),
        ("Open SMC data folder", lambda: os.startfile(str(DATA_DIR))),
    ):
        ctk.CTkButton(
            tb, text=text, height=32, fg_color="#2A2A31", hover_color="#3A3A44", font=("Segoe UI", 11), command=cmd,
        ).pack(side="left", padx=(0, 8))

    adv = card("About", "Advanced")
    adv_inner = ctk.CTkFrame(adv, fg_color="transparent")
    app._ent_upd_url = app._add_setting_row(adv_inner, "Update address:", getattr(cfg, "update_manifest_url", ""))

    def save_url(_e=None) -> None:
        cfg.update_manifest_url = app._ent_upd_url.get().strip()
        save_config(cfg)

    app._ent_upd_url.bind("<FocusOut>", save_url)
    adv_state = {"open": False}
    adv_btn = ctk.CTkButton(
        adv, text="Show advanced options", width=170, height=28, fg_color="#2A2A31", hover_color="#3A3A44",
        font=("Segoe UI", 10),
    )

    def toggle_adv() -> None:
        adv_state["open"] = not adv_state["open"]
        if adv_state["open"]:
            adv_inner.pack(fill="x", pady=(0, 10))
            adv_btn.configure(text="Hide advanced options")
        else:
            adv_inner.pack_forget()
            adv_btn.configure(text="Show advanced options")

    adv_btn.configure(command=toggle_adv)
    adv_btn.pack(anchor="w", padx=16, pady=(0, 12))

    show_tab(TABS[0])
    return frame

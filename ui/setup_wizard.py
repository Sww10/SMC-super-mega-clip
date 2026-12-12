"""First-run welcome wizard for SMC: a frameless, theme-coloured card that feels like part of the app."""

from __future__ import annotations

import threading
import tkinter as tk
from pathlib import Path
from tkinter import filedialog

import customtkinter as ctk

from config import (
    APP_DIR,
    AppConfig,
    _ensure_writable_dir,
    is_windows_startup_enabled,
    normalize_replay_slots,
    save_config,
    set_windows_startup,
)
from core.obs_config import (
    QUALITY_PRESETS,
    apply_capture_source_mode,
    apply_obs_quality_settings,
    detect_pc_profile,
    update_obs_replay_duration,
)
from core.win_integration import (
    is_explorer_open_with_registered,
    register_explorer_open_with,
    unregister_explorer_open_with,
)
from ui.dropdown import ThemedDropdown
from ui import theme_engine
from ui.themes import THEMES, get_theme as _P, set_active_theme

W, H_MAX, H_MIN = 780, 640, 560
STEPS = ("Look", "Quality", "Recording", "Controls", "Finish")

REPLAY_CHOICES = ((30, "30 sec"), (60, "1 min"), (120, "2 min"), (300, "5 min"), (600, "10 min"))


def _fmt_secs(n: int) -> str:
    return f"{n} sec" if n < 60 else (f"{n // 60} min" if n % 60 == 0 else f"{n // 60}:{n % 60:02d} min")
CAPTURE_CHOICES = (
    ("auto", "Smart Auto", "Follows your game, falls back to the screen"),
    ("screen", "Full Screen", "Always records the whole monitor"),
    ("game", "Game Only", "Records just the game window"),
)
_DEFAULT_MIC = "System default"
_OFF_MIC = "Off (no microphone)"
_SAVED_MIC = "Unavailable microphone"  # the saved one is unplugged: keep it unless another is picked


class SetupWizardDialog(tk.Toplevel):
    """4 short steps. Every page is built ONCE; changing a choice or the colour only re-paints widgets in place
    (nothing is destroyed or rebuilt, so nothing can hang)."""

    def __init__(self, master, cfg: AppConfig, on_done, hotkeys=None) -> None:
        super().__init__(master)
        self.hotkeys = hotkeys
        self._recorders: list = []
        self.withdraw()
        self.overrideredirect(True)
        self.cfg = cfg
        self.on_done = on_done
        self._step = 0
        self._busy = False
        self._paint: list = []

        self._pc = detect_pc_profile()
        cur_q = getattr(cfg, "quality_preset", "") or self._pc.recommended_preset
        if cur_q not in QUALITY_PRESETS:
            cur_q = self._pc.recommended_preset
        self._var_theme = ctk.StringVar(value=_P().get("id", "cyber_neon"))
        self._var_quality = ctk.StringVar(value=cur_q)
        self._var_capture = ctk.StringVar(value=getattr(cfg, "capture_mode", "auto") or "auto")
        slots = normalize_replay_slots(getattr(cfg, "replay_slots", None))
        prim = next((s for s in slots if s.get("primary") and s.get("enabled", True)), slots[0])
        self._var_replay = ctk.IntVar(value=int(prim.get("seconds", 60)))
        self._prim_hotkey = str(prim.get("hotkey", "") or "")
        self._var_autosort = ctk.BooleanVar(value=True if not cfg.setup_completed else bool(cfg.auto_sort_by_game))
        self._var_sound = ctk.BooleanVar(value=bool(cfg.ui_sounds))
        self._var_explorer = ctk.BooleanVar(
            value=is_explorer_open_with_registered() if cfg.setup_completed else True
        )
        self._var_startup = ctk.BooleanVar(value=is_windows_startup_enabled())
        self._var_clips = ctk.StringVar(value=cfg.clips_dir)
        self._var_mic = ctk.StringVar(value=_DEFAULT_MIC)
        self._mic_map: dict[str, str] = {}
        self._mic_seeded = False
        self._mic_dd: ThemedDropdown | None = None

        try:
            sh = self.winfo_screenheight()
            sc = float(ctk.ScalingTracker.get_window_scaling(self))
        except Exception:
            sh, sc = 1080, 1.0
        self._h = int(max(H_MIN, min(H_MAX, (sh - 90) / max(sc, 0.5))))

        self._build_all()
        self._repaint()
        self._place_and_show()
        threading.Thread(target=self._scan_mics, daemon=True).start()

    # ------------------------------------------------------------------ paint registry
    def _reg(self, w, fn) -> None:
        """Register a widget with fn(palette, wizard) -> kwargs. Called again on every colour/choice change."""
        self._paint.append((w, fn))

    def _repaint(self) -> None:
        pal = _P()
        st = theme_engine._state
        was = st.get("busy")
        st["busy"] = True  # the global theme engine must not "translate" our exact colours
        try:
            try:
                self.configure(bg=pal["border"])
            except Exception:
                pass
            for w, fn in self._paint:
                try:
                    w.configure(**fn(pal, self))
                except Exception:
                    pass
        finally:
            st["busy"] = was
        for r in self._recorders:
            try:
                r.apply_palette(pal)
            except Exception:
                pass

    def _skip_theme_engine(self, w) -> None:
        try:
            w.__dict__["_smc_skip"] = True
        except Exception:
            pass
        for c in w.winfo_children():
            self._skip_theme_engine(c)

    def _arm(self, tile, fn) -> None:
        def bind(w) -> None:
            try:
                w.bind("<Button-1>", lambda _e: fn(), add="+")
                w.configure(cursor="hand2")
            except Exception:
                pass
            for c in w.winfo_children():
                bind(c)

        bind(tile)

    # ------------------------------------------------------------------ window
    def _place_and_show(self) -> None:
        self.update_idletasks()
        w, h = self.winfo_reqwidth(), self.winfo_reqheight()
        try:
            root = self.master.winfo_toplevel()
            if not root.winfo_viewable():
                raise RuntimeError
            x = root.winfo_rootx() + (root.winfo_width() - w) // 2
            y = root.winfo_rooty() + (root.winfo_height() - h) // 2
        except Exception:
            x = (self.winfo_screenwidth() - w) // 2
            y = (self.winfo_screenheight() - h) // 2
        x = max(0, min(x, self.winfo_screenwidth() - w))
        y = max(0, min(y, self.winfo_screenheight() - h - 40))
        self.wm_geometry(f"{w}x{h}+{x}+{y}")
        try:
            from ui.apple_theme import animate_alpha, apply_win11_glass

            self.attributes("-alpha", 0.0)
            self.deiconify()
            try:
                import ctypes

                wid = self.winfo_id()
                apply_win11_glass(int(ctypes.windll.user32.GetParent(wid) or wid), rounded=True, backdrop="none")
            except Exception:
                pass
            animate_alpha(self, 0.0, 1.0, 160)
        except Exception:
            self.deiconify()
        self.lift()
        try:
            self.attributes("-topmost", True)
            self.focus_force()
            self.grab_set()
        except Exception:
            pass

    def _drag_start(self, e) -> None:
        self._dx, self._dy = e.x_root - self.winfo_x(), e.y_root - self.winfo_y()

    def _drag_move(self, e) -> None:
        self.wm_geometry(f"+{e.x_root - self._dx}+{e.y_root - self._dy}")

    # ------------------------------------------------------------------ build (once)
    def _build_all(self) -> None:
        self.configure(padx=1, pady=1)
        outer = ctk.CTkFrame(self, corner_radius=0, width=W, height=self._h)
        outer.pack(fill="both", expand=True)
        outer.pack_propagate(False)
        self._reg(outer, lambda p, s: {"fg_color": p["bg_surface"]})
        stripe = tk.Frame(outer, width=4)
        stripe.place(x=0, y=0, relheight=1.0)
        self._reg(stripe, lambda p, s: {"bg": p["accent"]})

        top = ctk.CTkFrame(outer, fg_color="transparent", height=58)
        top.pack(fill="x", padx=(26, 22), pady=(14, 0))
        top.pack_propagate(False)
        logo = ctk.CTkLabel(top, text="SMC", width=46, height=34, corner_radius=10, font=("Segoe UI", 13, "bold"))
        logo.pack(side="left")
        self._reg(logo, lambda p, s: {"fg_color": p["accent"], "text_color": p["accent_text"]})
        ttl = ctk.CTkLabel(top, text="Welcome Setup", font=("Segoe UI", 14, "bold"))
        ttl.pack(side="left", padx=12)
        self._reg(ttl, lambda p, s: {"text_color": p["text_primary"]})
        pills = ctk.CTkFrame(top, fg_color="transparent")
        pills.pack(side="right")
        for i, name in enumerate(STEPS):
            lb = ctk.CTkLabel(pills, text=name, height=26, corner_radius=13, width=80, font=("Segoe UI", 11, "bold"))
            lb.pack(side="left", padx=2)

            def pill(p, s, i=i, name=name):
                on, done = i == s._step, i < s._step
                return {
                    "text": ("✓ " if done else f"{i + 1} ") + name,
                    "fg_color": p["accent"] if on else (p["accent_soft"] if done else p["bg_elevated"]),
                    "text_color": p["accent_text"] if on else (p["text_primary"] if done else p["text_secondary"]),
                }

            self._reg(lb, pill)
        for wdg in (top, logo, ttl):
            wdg.bind("<ButtonPress-1>", self._drag_start)
            wdg.bind("<B1-Motion>", self._drag_move)

        foot = ctk.CTkFrame(outer, fg_color="transparent", height=64)
        foot.pack(side="bottom", fill="x", padx=(26, 22), pady=(0, 16))
        foot.pack_propagate(False)
        self._btn_next = ctk.CTkButton(
            foot, text="Continue  →", width=170, height=40, corner_radius=12, font=("Segoe UI", 13, "bold"),
            command=self._next,
        )
        self._btn_next.pack(side="right", pady=12)
        self._reg(self._btn_next, lambda p, s: {
            "fg_color": p["accent"], "hover_color": p["accent_hover"], "text_color": p["accent_text"],
            "text": "Start SMC ✓" if s._step == len(STEPS) - 1 else "Continue  →",
        })
        self._btn_back = ctk.CTkButton(
            foot, text="Back", width=90, height=40, corner_radius=12, font=("Segoe UI", 12, "bold"),
            command=self._back,
        )
        self._reg(self._btn_back, lambda p, s: {
            "fg_color": p["bg_elevated"], "hover_color": p["bg_hover"], "text_color": p["text_primary"]})
        self._foot = foot
        sep = ctk.CTkFrame(outer, height=1)
        sep.pack(side="bottom", fill="x", padx=22)
        self._reg(sep, lambda p, s: {"fg_color": p["border"]})

        host = ctk.CTkFrame(outer, fg_color="transparent")
        host.pack(fill="both", expand=True, padx=(30, 26), pady=(8, 6))
        self._pages = []
        for builder in (self._page_look, self._page_quality, self._page_record, self._page_controls, self._page_finish):
            pg = ctk.CTkFrame(host, fg_color="transparent")
            builder(pg)
            self._pages.append(pg)
        self._pages[0].pack(fill="both", expand=True)
        self._skip_theme_engine(outer)

    # ------------------------------------------------------------------ small builders
    def _heading(self, parent, title: str, sub: str) -> None:
        a = ctk.CTkLabel(parent, text=title, font=("Segoe UI", 24, "bold"), anchor="w")
        a.pack(fill="x", pady=(6, 0))
        self._reg(a, lambda p, s: {"text_color": p["text_primary"]})
        b = ctk.CTkLabel(parent, text=sub, font=("Segoe UI", 12), anchor="w", justify="left", wraplength=W - 90)
        b.pack(fill="x", pady=(2, 12))
        self._reg(b, lambda p, s: {"text_color": p["text_secondary"]})

    def _caption(self, parent, text: str, top: int = 0) -> None:
        c = ctk.CTkLabel(parent, text=text, font=("Segoe UI", 10, "bold"), anchor="w")
        c.pack(fill="x", pady=(top, 4))
        self._reg(c, lambda p, s: {"text_color": p["text_secondary"]})

    def _choice_tile(self, tile, var, key, accent_of=None) -> None:
        """Selected look for a tile that picks `key` in `var`."""
        def paint(p, s):
            sel = var.get() == key
            return {
                "fg_color": p["accent_soft"] if sel else p["bg_elevated"],
                "border_color": (accent_of or p["accent"]) if sel else p["border"],
            }

        self._reg(tile, lambda p, s: paint(p, s))
        self._arm_later.append((tile, lambda: self._pick(var, key)))

    def _pick(self, var, val) -> None:
        var.set(val)
        self._repaint()

    # ------------------------------------------------------------------ step 1: look
    def _page_look(self, p) -> None:
        self._arm_later = []
        self._heading(p, "Pick your colour", "Choose the look of SMC. You can change it any time in Settings.")
        grid = ctk.CTkFrame(p, fg_color="transparent")
        grid.pack(fill="x")
        for i, (tid, th) in enumerate(THEMES.items()):
            grid.grid_columnconfigure(i, weight=1, uniform="th")
            t = ctk.CTkFrame(grid, corner_radius=14, width=120, height=118, border_width=2)
            t.grid(row=0, column=i, padx=4, pady=2, sticky="nsew")
            t.grid_propagate(False)
            bar = ctk.CTkFrame(t, height=6, corner_radius=3, fg_color=th["accent"])
            bar.pack(fill="x", padx=12, pady=(14, 8))
            sw = ctk.CTkFrame(t, fg_color="transparent")
            sw.pack(pady=(0, 6))
            for col in (th["accent"], th["accent_secondary"]):
                ctk.CTkLabel(sw, text="", width=20, height=20, corner_radius=10, fg_color=col).pack(side="left", padx=2)
            nm = ctk.CTkLabel(t, text=th["name"], font=("Segoe UI", 11, "bold"))
            nm.pack()
            self._reg(nm, lambda pl, s: {"text_color": pl["text_primary"]})
            ck = ctk.CTkLabel(t, text=" ", font=("Segoe UI", 11, "bold"))
            ck.pack()
            self._reg(ck, lambda pl, s, tid=tid, c=th["accent"]: {
                "text": "✓" if s._var_theme.get() == tid else " ", "text_color": c})
            self._choice_tile(t, self._var_theme, tid, accent_of=th["accent"])
            self._arm_later[-1] = (t, lambda tid=tid: self._pick_theme(tid))

        prev = ctk.CTkFrame(p, corner_radius=14, border_width=1)
        prev.pack(fill="x", pady=(18, 0), padx=5)
        self._reg(prev, lambda pl, s: {"fg_color": pl["bg_base"], "border_color": pl["border"]})
        side = ctk.CTkFrame(prev, width=70, corner_radius=10)
        side.pack(side="left", fill="y", padx=10, pady=10)
        self._reg(side, lambda pl, s: {"fg_color": pl["bg_sidebar"]})
        for j in range(4):
            bar = ctk.CTkFrame(side, height=8, width=44, corner_radius=4)
            bar.pack(padx=12, pady=(14 if j == 0 else 8, 0))
            self._reg(bar, lambda pl, s, j=j: {"fg_color": pl["accent"] if j == 0 else pl["bg_hover"]})
        ctk.CTkFrame(side, height=14, fg_color="transparent").pack()
        main = ctk.CTkFrame(prev, fg_color="transparent")
        main.pack(side="left", fill="both", expand=True, padx=(0, 12), pady=10)
        for j in range(3):
            c = ctk.CTkFrame(main, corner_radius=10, height=40)
            c.pack(side="left", expand=True, fill="x", padx=4, pady=(0, 4))
            self._reg(c, lambda pl, s: {"fg_color": pl["bg_surface"]})
            pill = ctk.CTkFrame(c, corner_radius=6, height=14, width=70)
            pill.pack(padx=12, pady=12)
            self._reg(pill, lambda pl, s, j=j: {"fg_color": pl["accent"] if j == 1 else pl["bg_elevated"]})
        rec = ctk.CTkLabel(prev, text="● REC", font=("Segoe UI", 10, "bold"))
        rec.place(relx=1.0, x=-14, y=12, anchor="ne")
        self._reg(rec, lambda pl, s: {"text_color": pl["accent_secondary"], "fg_color": pl["bg_base"]})
        for t, fn in self._arm_later:
            self._arm(t, fn)

    def _pick_theme(self, tid: str) -> None:
        self._var_theme.set(tid)
        set_active_theme(tid)
        self._repaint()

    # ------------------------------------------------------------------ step 2: quality
    def _page_quality(self, p) -> None:
        self._heading(p, "Video quality", "Better quality means bigger files. We picked what suits your PC.")
        pc = self._pc
        hw = ctk.CTkLabel(p, text=f"🖥  {pc.gpu_name}  ·  {pc.ram_gb:g} GB RAM", font=("Segoe UI", 11, "bold"), anchor="w")
        hw.pack(fill="x", pady=(0, 8))
        self._reg(hw, lambda pl, s: {"text_color": pl["accent"]})
        for key, pr in QUALITY_PRESETS.items():
            t = ctk.CTkFrame(p, corner_radius=14, border_width=2)
            t.pack(fill="x", pady=4)
            row = ctk.CTkFrame(t, fg_color="transparent")
            row.pack(fill="x", padx=16, pady=9)
            dot = ctk.CTkLabel(row, text="○", font=("Segoe UI", 16), width=26)
            dot.pack(side="left")
            self._reg(dot, lambda pl, s, key=key: {
                "text": "●" if s._var_quality.get() == key else "○",
                "text_color": pl["accent"] if s._var_quality.get() == key else pl["text_secondary"]})
            col = ctk.CTkFrame(row, fg_color="transparent")
            col.pack(side="left", fill="x", expand=True, padx=8)
            head = ctk.CTkFrame(col, fg_color="transparent")
            head.pack(fill="x")
            nm = ctk.CTkLabel(head, text=pr.label, font=("Segoe UI", 13, "bold"))
            nm.pack(side="left")
            self._reg(nm, lambda pl, s: {"text_color": pl["text_primary"]})
            if key == pc.recommended_preset:
                rc = ctk.CTkLabel(head, text="Recommended", height=20, corner_radius=10,
                                  font=("Segoe UI", 10, "bold"), width=96)
                rc.pack(side="left", padx=8)
                self._reg(rc, lambda pl, s: {"fg_color": pl["accent"], "text_color": pl["accent_text"]})
            ds = ctk.CTkLabel(col, text=pr.description, font=("Segoe UI", 11), anchor="w", justify="left",
                              wraplength=W - 190)
            ds.pack(fill="x")
            self._reg(ds, lambda pl, s: {"text_color": pl["text_secondary"]})
            self._choice_tile_now(t, self._var_quality, key)

    def _choice_tile_now(self, tile, var, key) -> None:
        self._reg(tile, lambda p, s: {
            "fg_color": p["accent_soft"] if var.get() == key else p["bg_elevated"],
            "border_color": p["accent"] if var.get() == key else p["border"]})
        self._arm(tile, lambda: self._pick(var, key))

    # ------------------------------------------------------------------ step 3: recording
    def _page_record(self, p) -> None:
        self._heading(p, "How should SMC record?", "Three quick choices. Everything can be changed later in Settings.")
        self._caption(p, "WHAT TO CAPTURE")
        row = ctk.CTkFrame(p, fg_color="transparent")
        row.pack(fill="x")
        for key, title, desc in CAPTURE_CHOICES:
            t = ctk.CTkFrame(row, corner_radius=14, border_width=2)
            t.pack(side="left", expand=True, fill="both", padx=4)
            a = ctk.CTkLabel(t, text=title, font=("Segoe UI", 13, "bold"))
            a.pack(padx=12, pady=(12, 2))
            self._reg(a, lambda pl, s, key=key: {
                "text_color": pl["accent"] if s._var_capture.get() == key else pl["text_primary"]})
            b = ctk.CTkLabel(t, text=desc, font=("Segoe UI", 10), wraplength=190, justify="center")
            b.pack(padx=10, pady=(0, 12))
            self._reg(b, lambda pl, s: {"text_color": pl["text_secondary"]})
            self._choice_tile_now(t, self._var_capture, key)

        self._caption(p, "INSTANT REPLAY  ·  how far back a clip goes", top=18)
        chips = ctk.CTkFrame(p, fg_color="transparent")
        chips.pack(fill="x")
        choices = list(REPLAY_CHOICES)
        cur = int(self._var_replay.get())
        if cur not in [c[0] for c in choices]:
            choices.append((cur, _fmt_secs(cur)))
            choices.sort()
        for secs, lbl in choices:
            b = ctk.CTkButton(chips, text=lbl, height=38, corner_radius=19, font=("Segoe UI", 12, "bold"),
                              command=lambda sv=secs: self._pick(self._var_replay, sv))
            b.pack(side="left", expand=True, fill="x", padx=3)
            self._reg(b, lambda pl, s, sv=secs: (
                {"fg_color": pl["accent"], "hover_color": pl["accent_hover"], "text_color": pl["accent_text"]}
                if int(s._var_replay.get()) == sv else
                {"fg_color": pl["bg_elevated"], "hover_color": pl["bg_hover"], "text_color": pl["text_primary"]}))

    # ------------------------------------------------------------------ step 4: controls
    def _hk_row(self, parent, title: str, sub: str, initial: str, on_change):
        from ui.apple_theme import HotkeyRecorder

        r = ctk.CTkFrame(parent, fg_color="transparent")
        r.pack(fill="x", pady=5)
        col = ctk.CTkFrame(r, fg_color="transparent")
        col.pack(side="left", fill="x", expand=True)
        a = ctk.CTkLabel(col, text=title, font=("Segoe UI", 13, "bold"), anchor="w")
        a.pack(fill="x")
        self._reg(a, lambda pl, s: {"text_color": pl["text_primary"]})
        b = ctk.CTkLabel(col, text=sub, font=("Segoe UI", 10), anchor="w")
        b.pack(fill="x")
        self._reg(b, lambda pl, s: {"text_color": pl["text_secondary"]})
        hk = self.hotkeys
        rec = HotkeyRecorder(
            r, initial=initial or "", width=230, height=36, on_change=on_change,
            on_listen_start=(hk.pause if hk else None), on_listen_end=(hk.resume if hk else None),
        )
        rec.pack(side="right")
        self._recorders.append(rec)
        return rec

    def _hk_taken(self, hk: str, skip: str) -> str:
        hk = (hk or "").strip().lower()
        if not hk:
            return ""
        c = self.cfg
        named = {
            "record": ("recording", self._var_hk_record.get()),
            "replay": ("instant replay", self._var_hk_replay.get()),
            "overlay": ("opening SMC", getattr(c, "hotkey_overlay", "")),
            "marker": ("highlight marker", getattr(c, "hotkey_marker", "")),
            "ptt": ("push-to-talk", self._var_hk_ptt.get()),
            "micmode": ("the mic switch", getattr(c, "hotkey_mic_mode", "")),
            "reptog": ("replay on/off", getattr(c, "hotkey_replay_toggle", "")),
        }
        for k, (label, val) in named.items():
            if k != skip and (val or "").strip().lower() == hk:
                return label
        return ""

    def _page_controls(self, p) -> None:
        self._var_hk_record = ctk.StringVar(value=getattr(self.cfg, "hotkey_record", "") or "")
        self._var_hk_replay = ctk.StringVar(value=self._prim_hotkey)
        self._var_hk_ptt = ctk.StringVar(value=getattr(self.cfg, "hotkey_mic_ptt", "") or "")
        self._var_ptt_mode = ctk.BooleanVar(value=getattr(self.cfg, "mic_mode", "always") == "ptt")
        self._heading(p, "Your shortcuts", "Press a key combination while you play. No need to open SMC.")
        card = ctk.CTkFrame(p, corner_radius=14, border_width=1)
        card.pack(fill="x", padx=4)
        self._reg(card, lambda pl, s: {"fg_color": pl["bg_elevated"], "border_color": pl["border"]})
        inner = ctk.CTkFrame(card, fg_color="transparent")
        inner.pack(fill="x", padx=16, pady=10)
        self._hk_msg = ctk.CTkLabel(p, text=" ", font=("Segoe UI", 11, "bold"), anchor="w")
        self._reg(self._hk_msg, lambda pl, s: {"text_color": pl["danger"]})

        def make(var, skip, rec_ref):
            def on_change(val: str) -> None:
                val = (val or "").strip().lower()
                clash = self._hk_taken(val, skip) if val else ""
                if clash:
                    self._hk_msg.configure(text=f"{val.upper()} is already used for {clash}")
                    rec_ref[0].set(var.get())
                    return
                self._hk_msg.configure(text=" ")
                var.set(val)

            return on_change

        r1, r2 = [None], [None]
        r1[0] = self._hk_row(inner, "Start / stop recording", "Record a full session", self._var_hk_record.get(),
                             make(self._var_hk_record, "record", r1))
        r2[0] = self._hk_row(inner, "Save instant replay", "Saves the moment that just happened",
                             self._var_hk_replay.get(), make(self._var_hk_replay, "replay", r2))
        r3 = [None]
        r3[0] = self._hk_row(inner, "Mic push-to-talk key", "Hold it to be heard in your clips",
                             self._var_hk_ptt.get(), make(self._var_hk_ptt, "ptt", r3))
        sw_row = ctk.CTkFrame(inner, fg_color="transparent")
        sw_row.pack(fill="x", pady=(2, 4))
        sw_lbl = ctk.CTkLabel(sw_row, text="Record my mic only while I hold the key", font=("Segoe UI", 12), anchor="w")
        sw_lbl.pack(side="left")
        self._reg(sw_lbl, lambda pl, s: {"text_color": pl["text_primary"]})
        sw = ctk.CTkSwitch(sw_row, text="", variable=self._var_ptt_mode, width=44)
        sw.pack(side="right")
        self._reg(sw, lambda pl, s: {"progress_color": pl["accent"], "button_color": pl["text_primary"],
                                     "fg_color": pl["bg_hover"]})
        self._hk_msg.pack(fill="x", padx=6, pady=(6, 0))

        self._caption(p, "MICROPHONE", top=14)
        self._mic_dd = ThemedDropdown(p, self._var_mic, [_DEFAULT_MIC, _OFF_MIC], width=420, height=38)
        self._mic_dd.pack(anchor="w", padx=4)
        self._reg(self._mic_dd, lambda pl, s: {"fg_color": pl["bg_elevated"], "hover_color": pl["bg_hover"],
                                               "text_color": pl["text_primary"]})

    # ------------------------------------------------------------------ step 5: finish
    def _page_finish(self, p) -> None:
        self._heading(p, "Almost there", "Where to keep your clips, and a few things that make SMC feel at home.")
        self._caption(p, "CLIPS FOLDER")
        row = ctk.CTkFrame(p, fg_color="transparent")
        row.pack(fill="x", padx=4)
        ent = ctk.CTkEntry(row, textvariable=self._var_clips, height=38, corner_radius=10, font=("Segoe UI", 12))
        ent.pack(side="left", fill="x", expand=True)
        self._reg(ent, lambda pl, s: {"fg_color": pl["bg_elevated"], "border_color": pl["border"],
                                      "text_color": pl["text_primary"]})
        br = ctk.CTkButton(row, text="Browse", width=90, height=38, corner_radius=10, font=("Segoe UI", 12, "bold"),
                           command=self._browse_dir)
        br.pack(side="left", padx=(8, 0))
        self._reg(br, lambda pl, s: {"fg_color": pl["bg_hover"], "hover_color": pl["border"],
                                     "text_color": pl["text_primary"]})

        card = ctk.CTkFrame(p, corner_radius=14, border_width=1)
        card.pack(fill="x", pady=(18, 0), padx=4)
        self._reg(card, lambda pl, s: {"fg_color": pl["bg_elevated"], "border_color": pl["border"]})
        items = (
            (self._var_autosort, "Name and sort clips by game", "Detects the game, even in full screen"),
            (self._var_sound, "Save sound", "A subtle chime when a clip is saved"),
            (self._var_explorer, "“Play in SMC” in right-click menu", "Open any video fullscreen from Explorer"),
            (self._var_startup, "Start with Windows", "Runs quietly in the system tray"),
        )
        for i, (var, title, sub) in enumerate(items):
            r = ctk.CTkFrame(card, fg_color="transparent")
            r.pack(fill="x", padx=16, pady=(12 if i == 0 else 4, 12 if i == len(items) - 1 else 4))
            col = ctk.CTkFrame(r, fg_color="transparent")
            col.pack(side="left", fill="x", expand=True)
            a = ctk.CTkLabel(col, text=title, font=("Segoe UI", 12, "bold"), anchor="w")
            a.pack(fill="x")
            self._reg(a, lambda pl, s: {"text_color": pl["text_primary"]})
            b = ctk.CTkLabel(col, text=sub, font=("Segoe UI", 10), anchor="w")
            b.pack(fill="x")
            self._reg(b, lambda pl, s: {"text_color": pl["text_secondary"]})
            sw = ctk.CTkSwitch(r, text="", variable=var, width=44)
            sw.pack(side="right")
            self._reg(sw, lambda pl, s: {"progress_color": pl["accent"], "button_color": pl["text_primary"],
                                         "fg_color": pl["bg_hover"]})

    def _browse_dir(self) -> None:
        chosen = filedialog.askdirectory(initialdir=self._var_clips.get(), parent=self)
        if chosen:
            self._var_clips.set(chosen)
        try:
            self.lift()
            self.grab_set()
        except Exception:
            pass

    # ------------------------------------------------------------------ microphones
    def _scan_mics(self) -> None:
        try:
            from core.mic_devices import list_microphones

            devs = list_microphones()
        except Exception:
            devs = []

        def apply() -> None:
            try:
                self._mic_map.clear()
                for dev_id, name in devs:
                    lbl, n = name, 2
                    while lbl in self._mic_map:
                        lbl, n = f"{name} ({n})", n + 1
                    self._mic_map[lbl] = dev_id
                # show the saved choice; otherwise "Finish" would silently reset it to the default
                saved = str(getattr(self.cfg, "audio_mic_device", "default") or "default")
                if self._var_mic.get() == _DEFAULT_MIC and not self._mic_seeded:
                    self._var_mic.set(_OFF_MIC if saved == "off" else next(
                        (lb for lb, i in self._mic_map.items() if i == saved),
                        _DEFAULT_MIC if saved == "default" else _SAVED_MIC))
                self._mic_seeded = True
                if self._mic_dd is not None:
                    self._mic_dd._values = [_DEFAULT_MIC] + list(self._mic_map) + [_OFF_MIC]
            except Exception:
                pass

        try:
            self.after(0, apply)
        except Exception:
            pass

    # ------------------------------------------------------------------ navigation
    def _show_step(self, n: int) -> None:
        for i, pg in enumerate(self._pages):
            if i == n:
                pg.pack(fill="both", expand=True)
            else:
                pg.pack_forget()
        self._step = n
        if n > 0:
            if not self._btn_back.winfo_ismapped():
                self._btn_back.pack(side="right", padx=(0, 8), pady=12)
        else:
            self._btn_back.pack_forget()
        self._repaint()

    def _back(self) -> None:
        if self._step > 0:
            self._show_step(self._step - 1)

    def _next(self) -> None:
        if self._step < len(STEPS) - 1:
            self._show_step(self._step + 1)
        else:
            self._finish()

    def _finish(self) -> None:
        if self._busy:
            return
        self._busy = True
        try:
            self._btn_next.configure(text="Setting up…", state="disabled")
            self.update_idletasks()
        except Exception:
            pass
        clips_dir = self._var_clips.get().strip() or self.cfg.clips_dir
        if not _ensure_writable_dir(Path(clips_dir)):
            fallback = Path(APP_DIR) / "Clips"
            _ensure_writable_dir(fallback)
            clips_dir = str(fallback)
        q_key = self._var_quality.get()
        preset = QUALITY_PRESETS.get(q_key, QUALITY_PRESETS["high"])
        cap_mode = self._var_capture.get()
        secs = int(self._var_replay.get() or 60)

        # replay length goes into the primary slot; the buffer length follows the longest enabled slot
        slots = normalize_replay_slots(getattr(self.cfg, "replay_slots", None))
        prim = next((s for s in slots if s.get("primary") and s.get("enabled", True)), slots[0])
        prim["seconds"] = secs
        self.cfg.replay_slots = normalize_replay_slots(slots)
        longest = max([int(s["seconds"]) for s in self.cfg.replay_slots if s.get("enabled", True)] or [secs])
        self.cfg.replay_seconds = longest + 1

        mic_lbl = self._var_mic.get()
        if mic_lbl == _OFF_MIC:
            self.cfg.audio_mic_device = "off"
        elif mic_lbl in self._mic_map:
            self.cfg.audio_mic_device = self._mic_map[mic_lbl]
        elif mic_lbl == _DEFAULT_MIC and self._mic_seeded:
            self.cfg.audio_mic_device = "default"

        hr = self._var_hk_record.get().strip().lower()
        hp = self._var_hk_replay.get().strip().lower()
        self.cfg.hotkey_record = hr
        ptt = self._var_hk_ptt.get().strip().lower()
        self.cfg.hotkey_mic_ptt = ptt
        self.cfg.mic_mode = "ptt" if (self._var_ptt_mode.get() and ptt) else "always"
        prim["hotkey"] = hp
        self.cfg.replay_slots = normalize_replay_slots(slots)
        self.cfg.theme_id = self._var_theme.get()
        self.cfg.clips_dir = clips_dir
        self.cfg.quality_preset = q_key
        self.cfg.capture_mode = cap_mode
        self.cfg.auto_sort_by_game = self._var_autosort.get()
        self.cfg.ui_sounds = self._var_sound.get()
        self.cfg.run_on_startup = self._var_startup.get()
        self.cfg.setup_completed = True

        set_windows_startup(self.cfg.run_on_startup)
        if self._var_explorer.get():
            register_explorer_open_with()
        else:
            unregister_explorer_open_with()

        apply_obs_quality_settings(
            width=preset.width, height=preset.height, fps=preset.fps, encoder=preset.encoder,
            cqp=preset.cqp, bitrate_kbps=preset.bitrate_kbps, mode="embedded",
        )
        update_obs_replay_duration(longest + 1, mode="embedded")
        apply_capture_source_mode(cap_mode, mode="embedded")
        save_config(self.cfg)

        try:
            self.grab_release()
        except Exception:
            pass
        self.on_done()
        self.destroy()

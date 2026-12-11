"""Game filter dropdown: a dark popup with search, clip counts and sizes."""

from __future__ import annotations

import customtkinter as ctk

from ui.themes import get_theme as _P, mix as _mix

ALL_GAMES = "All Games"
OTHER = "Other apps"

# Window titles that are apps/tools rather than games.
_NON_GAME_WORDS = (
    "desktop", "claude", "nvidia", "snipping", "chrome", "firefox", "edge", "discord", "obs",
    "explorer", "settings", "spotify", "vscode", "code", "notepad", "whatsapp", "telegram",
    "zoom", "teams", "slack", "photoshop", "premiere", "capcut", "steam", "epic games launcher",
    "parsec", "antigravity", "lock screen", "smc",
)


def is_other_app(name: str) -> bool:
    low = (name or "").lower()
    return any(w in low for w in _NON_GAME_WORDS)


def matches_game(filter_value: str, clip_game: str) -> bool:
    if filter_value == ALL_GAMES:
        return True
    if filter_value == OTHER:
        return is_other_app(clip_game)
    return clip_game == filter_value


def _fmt_size(n: int) -> str:
    gb = n / 1024 ** 3
    if gb >= 1:
        return f"{gb:.1f} GB"
    return f"{max(1, int(n / 1024 ** 2))} MB"


class GamePicker(ctk.CTkButton):
    """Drop-in replacement for the old CTkOptionMenu (keeps .configure(values=) / .cget('values'))."""

    def __init__(self, master, variable: ctk.StringVar, get_clips, on_change, **kw) -> None:
        self._var = variable
        self._get_clips = get_clips
        self._on_change = on_change
        self._game_values: list[str] = [ALL_GAMES]
        self._popup = None
        kw.setdefault("anchor", "w")
        super().__init__(master, text="", command=self._toggle, **kw)
        self._var.trace_add("write", lambda *_: self._refresh_text())
        self._refresh_text()

    # --- OptionMenu compatibility
    def configure(self, **kw):  # type: ignore[override]
        if "values" in kw:
            self._game_values = list(kw.pop("values"))
        if kw:
            super().configure(**kw)

    def cget(self, key):  # type: ignore[override]
        if key == "values":
            return self._game_values
        return super().cget(key)

    def _refresh_text(self) -> None:
        v = self._var.get()
        try:
            super().configure(text=f"🎮  {v}   ▾")
        except Exception:
            pass

    # --- popup
    def _toggle(self) -> None:
        if self._popup is not None:
            self._close()
        else:
            self._open()

    def _close(self) -> None:
        if self._popup is not None:
            try:
                self._popup.destroy()
            except Exception:
                pass
            self._popup = None

    def _stats(self) -> dict[str, tuple[int, int]]:
        out: dict[str, list[int]] = {}
        for c in self._get_clips() or []:
            e = out.setdefault(c.game, [0, 0])
            e[0] += 1
            e[1] += int(getattr(c, "size_bytes", 0) or 0)
        return {k: (v[0], v[1]) for k, v in out.items()}

    def _open(self) -> None:
        import tkinter as tk

        stats = self._stats()
        games = [g for g in self._game_values if g != ALL_GAMES]
        real = sorted([g for g in games if not is_other_app(g)], key=lambda g: -stats.get(g, (0, 0))[0])
        others = [g for g in games if is_other_app(g)]
        total_n = sum(v[0] for v in stats.values())
        total_b = sum(v[1] for v in stats.values())
        oth_n = sum(stats.get(g, (0, 0))[0] for g in others)
        oth_b = sum(stats.get(g, (0, 0))[1] for g in others)

        win = tk.Toplevel(self)
        win.overrideredirect(True)
        win.attributes("-topmost", True)
        win.configure(bg=_P()["border"], padx=1, pady=1)
        card = ctk.CTkFrame(win, fg_color=_P()["bg_sidebar"], corner_radius=12)
        card.pack(fill="both", expand=True)

        search_var = ctk.StringVar()
        ent = ctk.CTkEntry(card, textvariable=search_var, placeholder_text="Find a game…",
                           height=30, corner_radius=8, fg_color=_P()["bg_base"], border_color=_P()["border"])
        if len(games) > 7:
            ent.pack(fill="x", padx=10, pady=(10, 4))
        scroll = ctk.CTkScrollableFrame(card, fg_color="transparent", width=290,
                                        height=min(430, 50 * (len(games) + 1) + 8))
        scroll.pack(fill="both", expand=True, padx=4, pady=(4, 8))

        current = self._var.get()

        def pick(v: str) -> None:
            self._var.set(v)
            self._close()
            self._on_change()

        def row(label: str, n: int, b: int, value: str, icon: str) -> None:
            sel = value == current
            r = ctk.CTkFrame(scroll, fg_color=_P()["accent_soft"] if sel else "transparent", corner_radius=8, height=46)
            r.pack(fill="x", padx=4, pady=1)
            r.pack_propagate(False)
            badge = ctk.CTkLabel(r, text=icon, width=30, height=30, corner_radius=15,
                                 fg_color=_P()["bg_elevated"], font=("Segoe UI Emoji", 13))
            badge.pack(side="left", padx=(8, 8), pady=8)
            col = ctk.CTkFrame(r, fg_color="transparent")
            col.pack(side="left", fill="both", expand=True)
            t = ctk.CTkLabel(col, text=label, anchor="w", font=("Segoe UI", 12, "bold"), text_color=_P()["text_primary"])
            t.pack(fill="x", pady=(6, 0))
            sub = ctk.CTkLabel(col, text=f"{n} clip{'s' if n != 1 else ''}  ·  {_fmt_size(b)}", anchor="w",
                               font=("Segoe UI", 10), text_color=_P()["text_secondary"])
            sub.pack(fill="x")
            if sel:
                ctk.CTkLabel(r, text="✓", text_color=_P()["accent"], font=("Segoe UI", 14, "bold")).pack(side="right", padx=10)
            widgets = (r, badge, col, t, sub)
            for w in widgets:
                w.bind("<Button-1>", lambda _e, v=value: pick(v))
                w.bind("<Enter>", lambda _e, rr=r, s=sel: rr.configure(fg_color=_mix(_P()["accent_soft"], _P()["accent"], 0.18) if s else _P()["bg_elevated"]))
                w.bind("<Leave>", lambda _e, rr=r, s=sel: rr.configure(fg_color=_P()["accent_soft"] if s else "transparent"))
                try:
                    w.configure(cursor="hand2")
                except Exception:
                    pass

        def header(text: str) -> None:
            ctk.CTkLabel(scroll, text=text, anchor="w", font=("Segoe UI", 10, "bold"),
                         text_color=_P()["text_secondary"]).pack(fill="x", padx=12, pady=(8, 2))

        def render(*_a) -> None:
            for w in scroll.winfo_children():
                w.destroy()
            q = search_var.get().strip().lower()
            if not q:
                row("All Games", total_n, total_b, ALL_GAMES, "🗂")
            allg = sorted(games, key=lambda g: (-stats.get(g, (0, 0))[0], g.lower()))
            for g in allg:
                if q and q not in g.lower():
                    continue
                n, b = stats.get(g, (0, 0))
                row(g, n, b, g, (g[:1] or "?").upper())

        search_var.trace_add("write", render)
        render()

        win.update_idletasks()
        pw, ph = max(310, win.winfo_reqwidth()), win.winfo_reqheight()
        x = self.winfo_rootx()
        y = self.winfo_rooty() + self.winfo_height() + 6
        x = max(6, min(x, self.winfo_screenwidth() - pw - 8))
        win.geometry(f"{pw}x{ph}+{x}+{y}")
        self._popup = win
        try:
            from ui.apple_theme import animate_alpha

            animate_alpha(win, 0.0, 1.0, 110)
        except Exception:
            pass
        self._was_down = True
        self._poll_outside()

    def _poll_outside(self) -> None:
        win = self._popup
        if win is None:
            return
        try:
            if not win.winfo_exists():
                self._popup = None
                return
            import ctypes
            from ctypes import wintypes as wt

            u = ctypes.windll.user32
            down = bool(u.GetAsyncKeyState(0x01) & 0x8000) or bool(u.GetAsyncKeyState(0x02) & 0x8000)
            if down and not self._was_down:
                pt = wt.POINT()
                u.GetCursorPos(ctypes.byref(pt))

                def inside(w) -> bool:
                    x, y = w.winfo_rootx(), w.winfo_rooty()
                    return x <= pt.x <= x + w.winfo_width() and y <= pt.y <= y + w.winfo_height()

                if not inside(win) and not inside(self):
                    self._close()
                    return
            self._was_down = down
        except Exception:
            pass
        self.after(50, self._poll_outside)

"""Statistics: how long you used the PC, which games and apps, and what your clips cost in disk space."""

from __future__ import annotations

import time
import tkinter as tk
from typing import TYPE_CHECKING

import customtkinter as ctk

from core.media_engine import format_size, get_storage_breakdown
from core.time_tracker import SYSTEM_APPS, format_hm
from ui.apple_theme import SegmentedPillBar

if TYPE_CHECKING:  # pragma: no cover
    from ui.overlay_app import ClipVaultApp

_PALETTE = ["#76B900", "#38BDF8", "#F59E0B", "#EC4899", "#A855F7", "#14B8A6", "#6B7280"]


def _card(parent, title: str, right: ctk.CTkBaseClass | None = None) -> ctk.CTkFrame:
    box = ctk.CTkFrame(parent, fg_color="#212121", corner_radius=10)
    box.pack(fill="x", pady=(0, 12))
    hdr = ctk.CTkFrame(box, fg_color="transparent")
    hdr.pack(fill="x", padx=16, pady=(12, 6))
    ctk.CTkLabel(hdr, text=title, font=("Segoe UI", 13, "bold"), text_color="#F5F5F7").pack(side="left")
    box._hdr = hdr  # type: ignore[attr-defined]
    return box


def build_stats_page(app: "ClipVaultApp", parent: ctk.CTkFrame) -> ctk.CTkFrame:
    frame = ctk.CTkFrame(parent, fg_color="transparent")
    ui: dict = {}
    app._stats_ui = ui
    app._stats_days = 7
    app._stats_system_open = False

    top = ctk.CTkFrame(frame, fg_color="#242424", height=54, corner_radius=0)
    top.pack(fill="x")
    top.pack_propagate(False)
    ctk.CTkLabel(top, text="Statistics", font=("Segoe UI", 15, "bold"), text_color="#FFFFFF").pack(side="left", padx=16)
    ctk.CTkButton(
        top, text="‹", width=30, height=30, fg_color="transparent", hover_color="#3A3A3A",
        font=("Segoe UI", 16), command=app._close_drawer,
    ).pack(side="right", padx=10)

    def on_period(val: str) -> None:
        app._stats_days = 30 if val.startswith("30") else 7
        refresh_stats_page(app)

    SegmentedPillBar(
        top, options=["7 days", "30 days"], initial="7 days", on_change=on_period, height=30
    ).pack(side="right", padx=8, pady=10)

    scroll = ctk.CTkScrollableFrame(frame, fg_color="transparent")
    scroll.pack(fill="both", expand=True, padx=14, pady=10)
    app._install_smooth_scroll(scroll, pixels_per_notch=95)

    # ---- KPI cards
    kp = ctk.CTkFrame(scroll, fg_color="transparent")
    kp.pack(fill="x", pady=(0, 12))
    for i in range(4):
        kp.grid_columnconfigure(i, weight=1, uniform="k")

    def kpi(col: int, title: str):
        c = ctk.CTkFrame(kp, fg_color="#212121", corner_radius=10)
        c.grid(row=0, column=col, padx=4, sticky="nsew")
        ctk.CTkLabel(c, text=title, font=("Segoe UI", 11), text_color="#A1A1AA").pack(pady=(12, 0))
        v = ctk.CTkLabel(c, text="-", font=("Segoe UI", 21, "bold"), text_color="#F5F5F7")
        v.pack()
        sub = ctk.CTkLabel(c, text="", font=("Segoe UI", 10), text_color="#8E92A0")
        sub.pack(pady=(0, 10))
        return v, sub

    ui["k_pc"] = kpi(0, "On the PC")
    ui["k_games"] = kpi(1, "In games")
    ui["k_rec"] = kpi(2, "Recording")
    ui["k_clips"] = kpi(3, "Clips")

    # ---- chart
    ch = _card(scroll, "Daily PC time")
    ui["delta"] = ctk.CTkLabel(ch._hdr, text="", font=("Segoe UI", 11, "bold"), text_color="#A3E635")
    ui["delta"].pack(side="right")
    ui["chart"] = tk.Canvas(ch, height=150, bg="#212121", highlightthickness=0, bd=0)
    ui["chart"].pack(fill="x", padx=16, pady=(0, 12))

    # ---- games
    g = _card(scroll, "Games")
    ui["games_box"] = ctk.CTkFrame(g, fg_color="transparent")
    ui["games_box"].pack(fill="x", padx=12, pady=(0, 10))

    # ---- apps
    a = _card(scroll, "Apps")
    ui["apps_box"] = ctk.CTkFrame(a, fg_color="transparent")
    ui["apps_box"].pack(fill="x", padx=12, pady=(0, 10))

    # ---- system (collapsed)
    s = _card(scroll, "System")
    ui["sys_total"] = ctk.CTkLabel(s._hdr, text="", font=("Segoe UI", 11), text_color="#8E92A0")
    ui["sys_total"].pack(side="left", padx=10)
    ui["sys_btn"] = ctk.CTkButton(
        s._hdr, text="Show", width=64, height=26, fg_color="#2A2A31", hover_color="#3A3A44", font=("Segoe UI", 10, "bold")
    )
    ui["sys_btn"].pack(side="right")
    ui["sys_box"] = ctk.CTkFrame(s, fg_color="transparent")

    def toggle_sys() -> None:
        app._stats_system_open = not app._stats_system_open
        if app._stats_system_open:
            ui["sys_box"].pack(fill="x", padx=12, pady=(0, 10))
            ui["sys_btn"].configure(text="Hide")
        else:
            ui["sys_box"].pack_forget()
            ui["sys_btn"].configure(text="Show")

    ui["sys_btn"].configure(command=toggle_sys)

    # ---- storage
    st = _card(scroll, "Storage")
    ui["stor_total"] = ctk.CTkLabel(st._hdr, text="", font=("Segoe UI", 11), text_color="#A1A1AA")
    ui["stor_total"].pack(side="left", padx=10)
    ctk.CTkButton(
        st._hdr, text="Free up space…", width=130, height=28, fg_color="#322325", hover_color="#991B1B",
        text_color="#FCA5A5", font=("Segoe UI", 11, "bold"), command=lambda: open_cleanup_dialog(app),
    ).pack(side="right")
    ui["stor_canvas"] = tk.Canvas(st, height=16, bg="#212121", highlightthickness=0, bd=0)
    ui["stor_canvas"].pack(fill="x", padx=16, pady=(0, 6))
    ui["stor_box"] = ctk.CTkFrame(st, fg_color="transparent")
    ui["stor_box"].pack(fill="x", padx=12, pady=(0, 10))
    return frame


def _row(parent, name: str, right_text: str, frac: float, color: str, sub: str = "", on_click=None) -> None:
    row = ctk.CTkFrame(parent, fg_color="#1A1A1D", corner_radius=8)
    row.pack(fill="x", padx=4, pady=3)
    left = ctk.CTkFrame(row, fg_color="transparent")
    left.pack(side="left", padx=12, pady=7)
    ctk.CTkLabel(left, text=name, font=("Segoe UI", 12, "bold"), text_color="#F0F0F0", anchor="w").pack(anchor="w")
    if sub:
        ctk.CTkLabel(left, text=sub, font=("Segoe UI", 10), text_color="#8E92A0", anchor="w").pack(anchor="w")
    ctk.CTkLabel(row, text=right_text, font=("Segoe UI", 12, "bold"), text_color=color, width=70, anchor="e").pack(
        side="right", padx=12
    )
    bar = ctk.CTkProgressBar(row, width=230, height=8, progress_color=color, fg_color="#2B2B30")
    bar.set(max(0.02, min(1.0, frac)))
    bar.pack(side="right", padx=8)
    if on_click:
        for w in (row, left, *left.winfo_children()):
            w.bind("<Button-1>", lambda _e, f=on_click: f(), add="+")
            try:
                w.configure(cursor="hand2")
            except Exception:
                pass


def refresh_stats_page(app: "ClipVaultApp") -> None:
    ui = getattr(app, "_stats_ui", None)
    if not ui:
        return
    days = int(getattr(app, "_stats_days", 7))
    data = app.tracker.get_range_summary(days)
    clips = list(app._clips)
    clip_games = {(c.game or "").lower() for c in clips}
    game_clip_count: dict[str, int] = {}
    game_clip_bytes: dict[str, int] = {}
    for c in clips:
        k = (c.game or "General")
        game_clip_count[k.lower()] = game_clip_count.get(k.lower(), 0) + 1
        game_clip_bytes[k.lower()] = game_clip_bytes.get(k.lower(), 0) + int(c.size_bytes)

    games: dict[str, int] = {}
    apps: dict[str, int] = {}
    system: dict[str, int] = {}
    for name, sec in data["apps"].items():
        if name in SYSTEM_APPS:
            system[name] = sec
        elif name.lower() in clip_games:
            games[name] = sec
        else:
            apps[name] = sec

    # KPI
    cutoff = time.time() - days * 86400
    n_clips = sum(1 for c in clips if c.created_at >= cutoff)
    ui["k_pc"][0].configure(text=format_hm(data["total_pc"]))
    ui["k_pc"][1].configure(text=f"last {days} days")
    ui["k_games"][0].configure(text=format_hm(sum(games.values())))
    ui["k_games"][1].configure(text=f"{len(games)} game(s)")
    ui["k_rec"][0].configure(text=format_hm(data["total_rec"]))
    ui["k_rec"][1].configure(text="time recorded")
    ui["k_clips"][0].configure(text=str(n_clips))
    ui["k_clips"][1].configure(text=f"{len(clips)} in total")
    prev = data["prev_pc"]
    if prev > 0:
        pct = int(round((data["total_pc"] - prev) / prev * 100))
        ui["delta"].configure(text=f"{'+' if pct >= 0 else ''}{pct}% vs the {days} days before", text_color="#FBBF24" if pct > 25 else "#A3E635")
    else:
        ui["delta"].configure(text="", text_color="#A1A1AA")

    # chart with a real scale
    cv: tk.Canvas = ui["chart"]
    cv.update_idletasks()
    w = max(360, cv.winfo_width() or 780)
    h = 150
    cv.delete("all")
    ds = data["days"]
    peak = max([d["pc"] for d in ds] + [600])
    step = 3600 if peak > 7200 else 1800 if peak > 3600 else 600
    top_v = ((peak // step) + 1) * step
    left, right, ptop, pbot = 46, 8, 10, 22
    plot_h = h - ptop - pbot
    for k in range(0, int(top_v // step) + 1):
        val = k * step
        y = ptop + plot_h - (val / top_v) * plot_h
        cv.create_line(left, y, w - right, y, fill="#2D2D33")
        cv.create_text(left - 6, y, text=format_hm(val) if val else "0", fill="#8E92A0", font=("Segoe UI", 8), anchor="e")
    n = max(1, len(ds))
    slot = (w - left - right) / n
    bw = max(4, min(34, slot * 0.62))
    for i, d in enumerate(ds):
        cx = left + slot * (i + 0.5)
        bh = (d["pc"] / top_v) * plot_h
        y1 = ptop + plot_h
        cv.create_rectangle(cx - bw / 2, y1 - max(1, bh), cx + bw / 2, y1, fill="#76B900" if d["today"] else "#38BDF8", outline="")
        if days <= 7 or i % 5 == 0 or d["today"]:
            cv.create_text(cx, h - 9, text="Today" if d["today"] and days <= 7 else d["label"], fill="#A1A1AA", font=("Segoe UI", 9))
        if days <= 7 and d["pc"] > 0:
            cv.create_text(cx, y1 - bh - 8, text=format_hm(d["pc"]), fill="#E5E5EA", font=("Segoe UI", 8, "bold"))

    def fill(box, items: dict[str, int], color: str, limit: int, empty: str, clickable: bool = False) -> None:
        for c in box.winfo_children():
            c.destroy()
        ranked = sorted(items.items(), key=lambda kv: kv[1], reverse=True)[:limit]
        if not ranked:
            ctk.CTkLabel(box, text=empty, font=("Segoe UI", 11), text_color="#808080").pack(pady=10)
            return
        mx = ranked[0][1] or 1
        for nm, sec in ranked:
            sub = ""
            cb = None
            if clickable:
                cnt = game_clip_count.get(nm.lower(), 0)
                sz = game_clip_bytes.get(nm.lower(), 0)
                sub = f"{cnt} clip{'s' if cnt != 1 else ''} · {format_size(sz)}  ·  click to open them"
                cb = lambda g=nm: app._open_gallery_for_game(g)
            _row(box, nm, format_hm(sec), sec / mx, color, sub, cb)

    fill(ui["games_box"], games, "#76B900", 8, "No games tracked in this period yet.", clickable=True)
    fill(ui["apps_box"], apps, "#38BDF8", 8, "No other apps tracked yet.")
    fill(ui["sys_box"], system, "#6B7280", 8, "Nothing here.")
    ui["sys_total"].configure(text=format_hm(sum(system.values())) + " (Lock screen, Explorer, SMC…)")

    # storage
    breakdown = get_storage_breakdown(clips)
    total = sum(b for _, b, _ in breakdown)
    ui["stor_total"].configure(text=f"{format_size(total)} in {len(clips)} clips")
    sc: tk.Canvas = ui["stor_canvas"]
    sc.update_idletasks()
    sw = max(300, sc.winfo_width() or 780)
    sc.delete("all")
    x = 0.0
    for i, (_g, b, _n) in enumerate(breakdown[:6]):
        seg = (b / total) * sw if total else 0
        sc.create_rectangle(x, 0, x + seg, 16, fill=_PALETTE[i % len(_PALETTE)], outline="")
        x += seg
    if total and len(breakdown) > 6:
        rest = sum(b for _, b, _ in breakdown[6:])
        sc.create_rectangle(x, 0, x + (rest / total) * sw, 16, fill=_PALETTE[6], outline="")
    sbox = ui["stor_box"]
    for c in sbox.winfo_children():
        c.destroy()
    for i, (gname, b, n) in enumerate(breakdown[:7]):
        line = ctk.CTkFrame(sbox, fg_color="transparent")
        line.pack(fill="x", padx=6, pady=1)
        ctk.CTkLabel(line, text="●", text_color=_PALETTE[i % len(_PALETTE)], width=18, font=("Segoe UI", 12)).pack(side="left")
        ctk.CTkLabel(line, text=gname, font=("Segoe UI", 11), anchor="w").pack(side="left")
        ctk.CTkLabel(line, text=f"{format_size(b)}  ·  {n} clip{'s' if n != 1 else ''}", font=("Segoe UI", 11), text_color="#A1A1AA").pack(side="right")
    if not breakdown:
        ctk.CTkLabel(sbox, text="No clips stored yet.", text_color="#808080").pack(pady=6)


def open_cleanup_dialog(app: "ClipVaultApp") -> None:
    """Preview what will be deleted (count and size) before anything is removed."""
    win = ctk.CTkToplevel(app.root)
    win.title("Free up space")
    win.configure(fg_color="#1B1B1E")
    win.geometry("460x330")
    win.attributes("-topmost", True)
    win.resizable(False, False)
    app._modal_open = True
    win.protocol("WM_DELETE_WINDOW", lambda: _close())

    def _close() -> None:
        app._modal_open = False
        win.destroy()

    ctk.CTkLabel(win, text="Free up space", font=("Segoe UI", 16, "bold")).pack(anchor="w", padx=20, pady=(18, 2))
    ctk.CTkLabel(
        win, text="Delete old clips. Favorites ★, clips with highlights and your edits are always kept.",
        font=("Segoe UI", 11), text_color="#A1A1AA", wraplength=410, justify="left", anchor="w",
    ).pack(fill="x", padx=20)
    row = ctk.CTkFrame(win, fg_color="transparent")
    row.pack(fill="x", padx=20, pady=14)
    ctk.CTkLabel(row, text="Older than", font=("Segoe UI", 12)).pack(side="left")
    days_var = ctk.StringVar(value="30 days")
    summary = ctk.CTkLabel(win, text="", font=("Segoe UI", 13, "bold"), text_color="#F5F5F7")
    del_btn = ctk.CTkButton(
        win, text="Delete", height=36, fg_color="#7F1D1D", hover_color="#B91C1C", font=("Segoe UI", 12, "bold")
    )

    def candidates() -> list:
        d = int(days_var.get().split()[0])
        cut = time.time() - d * 86400
        out = []
        for c in app._clips:
            low = c.name.lower()
            edited = any(t in low for t in ("_cut_", "_merged", "_trim", "_mix"))
            if c.created_at < cut and not app._is_favorite(c) and not getattr(c, "markers", None) and not edited:
                out.append(c)
        return out

    def update(*_a) -> None:
        cs = candidates()
        sz = sum(c.size_bytes for c in cs)
        if cs:
            summary.configure(text=f"{len(cs)} clips · {format_size(sz)} will be deleted")
            del_btn.configure(state="normal", text=f"Delete {len(cs)} clips")
        else:
            summary.configure(text="Nothing to delete with these settings")
            del_btn.configure(state="disabled", text="Delete")

    ctk.CTkOptionMenu(
        row, variable=days_var, values=["7 days", "14 days", "30 days", "60 days", "90 days"], width=120, command=update,
        fg_color="#2E2E34",
    ).pack(side="left", padx=10)
    summary.pack(anchor="w", padx=20, pady=(4, 10))

    def do_delete() -> None:
        cs = candidates()
        freed = 0
        for c in cs:
            size = c.size_bytes
            if app._safe_delete_file(c.path):
                freed += size
        _close()
        app.refresh_clips(force=True)
        refresh_stats_page(app)
        app.toast.show("Space freed", f"{format_size(freed)} reclaimed", duration_ms=2500)

    del_btn.configure(command=do_delete)
    del_btn.pack(fill="x", padx=20, pady=(0, 8))
    ctk.CTkButton(win, text="Cancel", height=34, fg_color="#2A2A31", hover_color="#3A3A44", command=_close).pack(
        fill="x", padx=20
    )
    update()
    win.update_idletasks()
    try:
        rx, ry = app.root.winfo_rootx(), app.root.winfo_rooty()
        rw, rh = app.root.winfo_width(), app.root.winfo_height()
        win.geometry(f"+{rx + max(20, (rw - 460) // 2)}+{ry + max(20, (rh - 330) // 2)}")
    except Exception:
        pass
    win.grab_set()

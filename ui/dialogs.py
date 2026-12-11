"""Dark, in-app dialogs that match SMC (instead of the grey Windows message boxes)."""

from __future__ import annotations

import tkinter as tk

import customtkinter as ctk

from ui.themes import get_theme as _P, mix as _mix


def ask_confirm(
    parent,
    title: str,
    message: str,
    detail: str = "",
    confirm_text: str = "Delete",
    cancel_text: str = "Cancel",
    danger: bool = True,
    icon: str = "🗑",
) -> bool:
    """Modal yes/no card. Returns True when the user confirms."""
    result = {"ok": False}
    root = parent.winfo_toplevel()
    # frameless card (no Windows title bar): it should feel like part of SMC, not a separate window
    win = tk.Toplevel(root)
    win.withdraw()
    win.overrideredirect(True)
    win.configure(bg=_P()["border"], padx=1, pady=1)

    body = ctk.CTkFrame(win, fg_color=_P()["bg_surface"], corner_radius=0, border_width=0)
    body.pack(fill="both", expand=True)
    # accent stripe on the left, same language as the toasts
    tk.Frame(body, bg="#DC2626" if danger else _P()["accent"], width=4).place(x=0, y=0, relheight=1.0)

    head = ctk.CTkFrame(body, fg_color="transparent")
    head.pack(fill="x", padx=20, pady=(18, 4))
    ctk.CTkLabel(
        head, text=icon, width=40, height=40, corner_radius=20,
        fg_color=_mix(_P()["bg_surface"], "#EF4444", 0.28) if danger else _P()["accent_soft"], font=("Segoe UI Emoji", 18),
    ).pack(side="left")
    ctk.CTkLabel(
        head, text=title, font=("Segoe UI", 16, "bold"), text_color=_P()["text_primary"], anchor="w",
    ).pack(side="left", padx=12)

    ctk.CTkLabel(
        body, text=message, font=("Segoe UI", 12), text_color=_P()["text_primary"], anchor="w",
        justify="left", wraplength=360,
    ).pack(fill="x", padx=22, pady=(8, 0))
    if detail:
        ctk.CTkLabel(
            body, text=detail, font=("Segoe UI", 11), text_color=_P()["text_secondary"], anchor="w",
            justify="left", wraplength=360,
        ).pack(fill="x", padx=22, pady=(4, 0))

    btns = ctk.CTkFrame(body, fg_color="transparent")
    btns.pack(fill="x", padx=20, pady=(18, 18))

    def finish(ok: bool) -> None:
        result["ok"] = ok
        try:
            win.grab_release()
        except Exception:
            pass
        win.destroy()

    ctk.CTkButton(
        btns, text=confirm_text, width=130, height=36, corner_radius=10,
        fg_color="#DC2626" if danger else _P()["accent"], hover_color="#B91C1C" if danger else _P()["accent_hover"],
        text_color="#FFFFFF" if danger else _P()["accent_text"], font=("Segoe UI", 12, "bold"),
        command=lambda: finish(True),
    ).pack(side="right")
    ctk.CTkButton(
        btns, text=cancel_text, width=100, height=36, corner_radius=10,
        fg_color=_P()["bg_elevated"], hover_color=_P()["bg_hover"], text_color=_P()["text_primary"],
        font=("Segoe UI", 12, "bold"), command=lambda: finish(False),
    ).pack(side="right", padx=(0, 8))

    win.bind("<Escape>", lambda _e: finish(False))
    win.bind("<Return>", lambda _e: finish(True))
    win.protocol("WM_DELETE_WINDOW", lambda: finish(False))

    win.update_idletasks()
    w, h = max(420, win.winfo_reqwidth()), win.winfo_reqheight()
    try:
        x = root.winfo_rootx() + (root.winfo_width() - w) // 2
        y = root.winfo_rooty() + (root.winfo_height() - h) // 3
    except Exception:
        x, y = 200, 200
    geo = f"{w}x{h}+{max(0, x)}+{max(0, y)}"
    # plain Tk geometry: CTk's own geometry() rescales by DPI and made the card jump around
    def _place() -> None:
        try:
            win.wm_geometry(geo)
        except Exception:
            pass

    _place()
    win.after(40, _place)
    win.after(220, _place)  # CTkToplevel re-applies its own size shortly after opening
    try:
        from ui.apple_theme import animate_alpha, apply_win11_glass

        win.attributes("-alpha", 0.0)
        win.deiconify()
        try:
            import ctypes

            _wid = win.winfo_id()
            apply_win11_glass(int(ctypes.windll.user32.GetParent(_wid) or _wid), rounded=True, backdrop="none")
        except Exception:
            pass
        animate_alpha(win, 0.0, 1.0, 130)
    except Exception:
        win.deiconify()
    win.lift()
    try:
        win.attributes("-topmost", True)
        win.focus_force()
        win.grab_set()
    except Exception:
        pass
    win.wait_window()
    return result["ok"]


def show_error(parent, title: str, message: str) -> None:
    ask_confirm(parent, title, message, confirm_text="OK", cancel_text="Close", danger=False, icon="⚠")

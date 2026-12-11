"""Theme engine: re-colours the whole widget tree from a palette.

The app was drawn once in the default dark look (the "baseline"). Instead of listing every
hex by hand, each colour is classified once per widget property:

  ("key", name)  - it IS a palette colour (e.g. bg_surface): follows that role in any theme
  ("hex", value) - a hand-picked baseline colour: translated by role with `map_hex`
                   (neutrals through the palette's surface ramp, the green accent family to the
                   theme accent, other hues keep their hue but flip lightness on light themes)

The original classification is kept on the widget, so switching themes many times never
drifts, and widgets created later (gallery cards, pills, popups) are coloured when they are
first shown (see `install`). A final contrast pass guarantees readable text on every fill.
"""

from __future__ import annotations

import colorsys

# --------------------------------------------------------------------------- colour maths
_BASELINE = {  # the default dark palette the UI code was written against
    "bg_base": "#141416", "bg_sidebar": "#1B1B1E", "bg_surface": "#202024",
    "bg_elevated": "#2A2A2F", "bg_hover": "#34343A", "text_secondary": "#A1A1AA",
    "text_primary": "#F5F5F7",
}
KEY_ORDER = (
    "bg_base", "bg_sidebar", "bg_surface", "bg_elevated", "bg_hover", "border",
    "accent", "accent_hover", "accent_soft", "accent_text", "text_primary", "text_secondary",
    "danger", "accent_secondary", "timeline_bg",
)


def _rgb(h: str) -> tuple[float, float, float]:
    return int(h[1:3], 16) / 255.0, int(h[3:5], 16) / 255.0, int(h[5:7], 16) / 255.0


def _hex(r: float, g: float, b: float) -> str:
    c = lambda v: max(0, min(255, int(round(v * 255))))
    return "#%02X%02X%02X" % (c(r), c(g), c(b))


def hls(h: str) -> tuple[float, float, float]:
    r, g, b = _rgb(h)
    return colorsys.rgb_to_hls(r, g, b)  # h, l, s


def from_hls(h: float, l: float, s: float) -> str:
    return _hex(*colorsys.hls_to_rgb(h % 1.0, max(0.0, min(1.0, l)), max(0.0, min(1.0, s))))


def mix(a: str, b: str, t: float) -> str:
    ar, ag, ab = _rgb(a)
    br, bg, bb = _rgb(b)
    t = max(0.0, min(1.0, t))
    return _hex(ar + (br - ar) * t, ag + (bg - ag) * t, ab + (bb - ab) * t)


def luminance(h: str) -> float:
    def lin(v: float) -> float:
        return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4

    r, g, b = _rgb(h)
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)


def contrast(a: str, b: str) -> float:
    la, lb = luminance(a), luminance(b)
    if la < lb:
        la, lb = lb, la
    return (la + 0.05) / (lb + 0.05)


def _is_hex(v) -> bool:
    return isinstance(v, str) and len(v) == 7 and v[0] == "#"


# --------------------------------------------------------------------------- baseline -> palette
_BASE_ANCHORS = sorted(
    (hls(_BASELINE[k])[1], k)
    for k in ("bg_base", "bg_sidebar", "bg_surface", "bg_elevated", "bg_hover", "text_secondary", "text_primary")
)
_ACCENT_HUE = hls("#76B900")[0]


def _neutral(l: float, pal: dict) -> str:
    pts = [(lv, pal[k]) for lv, k in _BASE_ANCHORS]
    if l <= pts[0][0]:
        base = pts[0][1]
        if pal["mode"] == "light":
            return base
        depth = (pts[0][0] - l) / max(0.001, pts[0][0])
        return mix(base, "#000000", min(0.6, depth * 0.6))
    if l >= pts[-1][0]:
        return pts[-1][1]
    for (l0, c0), (l1, c1) in zip(pts, pts[1:]):
        if l0 <= l <= l1:
            return mix(c0, c1, (l - l0) / max(0.0001, l1 - l0))
    return pts[-1][1]


_DEFAULT_PAL: dict | None = None


def _default_pal() -> dict:
    global _DEFAULT_PAL
    if _DEFAULT_PAL is None:
        from ui.themes import BASELINE

        _DEFAULT_PAL = BASELINE
    return _DEFAULT_PAL


def map_hex(color: str, pal: dict) -> str:
    """Translate one baseline (dark-theme) colour into palette `pal`."""
    up = color.upper()
    if pal.get("id") == "nvidia_night":  # the baseline look: nothing to translate
        return up
    dp = _default_pal()
    for k in KEY_ORDER:  # a colour that IS a baseline role colour maps to that role exactly
        v = dp.get(k)
        if _is_hex(v) and v.upper() == up:
            return pal[k]
    h, l, s = hls(color)
    light = pal["mode"] == "light"
    r, g, b = _rgb(color)
    chroma = max(r, g, b) - min(r, g, b)
    if chroma < 0.10 or (s < 0.32 and l < 0.55):  # neutral: greys, slates, black, white
        return _neutral(l, pal)
    # the green brand accent family -> the theme accent
    if abs(((h - _ACCENT_HUE + 0.5) % 1.0) - 0.5) < 0.07 and s > 0.30:
        if l < 0.28:
            return mix(pal["accent_soft"], pal["accent"], l / 0.28 * 0.35)
        if l < 0.62:
            return mix(pal["accent_hover"], pal["accent"], (l - 0.28) / 0.34)
        return pal["accent_hover"] if light else mix(pal["accent"], pal["text_primary"], 0.30)
    # any other hue (red, amber, blue, teal ...): keep the hue, adapt lightness to the theme
    if light:
        if l < 0.38:  # dark tint -> pale tint
            return from_hls(h, 0.92 - l * 0.55, s * 0.85)
        # bright colour (text / icon / fill on dark) -> deeper version that reads on white
        out_l = max(0.30, 0.50 - (l - 0.38) * 0.40)
        out = from_hls(h, out_l, s * 0.9)
        while out_l > 0.22 and contrast(out, pal["bg_surface"]) < 3.8:
            out_l -= 0.03
            out = from_hls(h, out_l, s * 0.9)
        return out
    # dark themes: tint very dark fills toward the surface so they sit in the theme
    if l < 0.20:
        return mix(color, pal["bg_surface"], 0.25)
    return color


# --------------------------------------------------------------------------- classification
def classify(color: str, prev_pal: dict) -> tuple[str, str]:
    up = color.upper()
    for k in KEY_ORDER:
        v = prev_pal.get(k)
        if _is_hex(v) and v.upper() == up:
            return ("key", k)
    return ("hex", up)


def resolve(orig: tuple[str, str], pal: dict) -> str:
    kind, val = orig
    if kind == "key":
        return pal[val]
    return map_hex(val, pal)


def readable(text: str, fill: str, pal: dict, minimum: float = 4.0) -> str:
    """Return `text` if it is readable on `fill`, otherwise the best of the theme's text colours."""
    if contrast(text, fill) >= minimum:
        return text
    best, best_c = text, contrast(text, fill)
    for cand in (pal["text_primary"], pal["accent_text"], "#FFFFFF", "#0B0B0D"):
        c = contrast(cand, fill)
        if c > best_c:
            best, best_c = cand, c
    return best


# --------------------------------------------------------------------------- widget walker
CTK_PROPS = (
    "bg_color", "fg_color", "hover_color", "border_color", "text_color", "progress_color", "button_color",
    "button_hover_color", "scrollbar_fg_color", "scrollbar_button_color", "scrollbar_button_hover_color",
    "text_color_disabled", "placeholder_text_color", "dropdown_fg_color", "dropdown_hover_color",
    "dropdown_text_color", "selected_color", "selected_hover_color", "unselected_color",
    "unselected_hover_color", "label_fg_color", "label_text_color",
)
TK_PROPS = (
    "bg", "fg", "highlightbackground", "highlightcolor", "activebackground", "activeforeground",
    "insertbackground", "selectbackground", "selectforeground", "disabledforeground",
)

_ctk = None
_tk = None


def _mods():
    global _ctk, _tk
    if _ctk is None:
        import customtkinter as c
        import tkinter as t

        _ctk, _tk = c, t
    return _ctk, _tk


def _is_ctk_internal(w) -> bool:
    """tk widgets that customtkinter draws itself (canvas, label, entry ...) are driven by their
    owner's configure(); touching them directly fights its redraw."""
    ctk, _ = _mods()
    m = getattr(w, "master", None)
    if m is None or not type(m).__module__.startswith("customtkinter"):
        return False
    try:
        return any(v is w for v in vars(m).values())
    except Exception:
        return False


def _fill_of(w) -> str | None:
    """Colour that is really visible behind `w` (climbs through transparent parents)."""
    ctk, tk = _mods()
    cur = w
    for _ in range(40):
        if cur is None:
            return None
        for prop in ("fg_color", "bg"):
            try:
                v = cur.cget(prop)
            except Exception:
                continue
            if _is_hex(v):
                return v
        cur = getattr(cur, "master", None)
    return None


def theme_widget(w, pal: dict, prev_pal: dict) -> None:
    ctk, tk = _mods()
    if w.__dict__.get("_smc_skip") or _is_ctk_internal(w):
        return
    if isinstance(w, ctk.CTkBaseClass) or isinstance(w, ctk.CTkScrollableFrame):
        props = CTK_PROPS
    elif isinstance(w, (tk.Canvas, tk.Frame, tk.Label, tk.Toplevel, tk.Text, tk.Button, tk.Entry, tk.Listbox)):
        props = TK_PROPS
    else:
        return
    try:
        orig = w.__dict__.setdefault("_smc_orig", {})
        applied = w.__dict__.setdefault("_smc_applied", {})
    except Exception:
        return
    updates: dict[str, str] = {}
    for prop in props:
        try:
            cur = w.cget(prop)
        except Exception:
            continue
        if not _is_hex(cur):
            continue
        cu = cur.upper()
        if prop == "bg_color":
            # what customtkinter paints behind rounded corners / transparent areas: always the
            # colour that is really behind the widget now (never translated on its own)
            behind = _fill_of(getattr(w, "master", None))
            if _is_hex(behind):
                updates[prop] = behind
            continue
        if prop not in orig or applied.get(prop) != cu:
            orig[prop] = classify(cu, prev_pal)  # new widget, or app code recoloured it
        updates[prop] = resolve(orig[prop], pal)

    # readable text on its own fill (buttons, pills, badges) or on what is behind it
    tkey = "text_color" if "text_color" in updates else ("fg" if "fg" in updates else None)
    if tkey:
        fill = updates.get("fg_color") or updates.get("bg")
        if not _is_hex(fill):
            fill = None
            try:
                fill = _fill_of(w.master)
            except Exception:
                fill = None
        if _is_hex(fill):
            updates[tkey] = readable(updates[tkey], fill, pal)

    dkey = "text_color_disabled"
    if dkey in updates:
        fill = updates.get("fg_color")
        if _is_hex(fill):
            updates[dkey] = readable(updates[dkey], fill, pal, 2.6)

    changed = {}
    for prop, val in updates.items():
        try:
            if str(w.cget(prop)).upper() != val.upper():
                changed[prop] = val
        except Exception:
            changed[prop] = val
    if changed:
        _state["busy"] = True
        try:
            try:
                w.configure(**changed)
            except Exception:
                for prop, val in changed.items():
                    try:
                        w.configure(**{prop: val})
                    except Exception:
                        pass
        finally:
            _state["busy"] = False
    for prop, val in updates.items():
        applied[prop] = val.upper()
    if isinstance(w, ctk.CTkScrollableFrame):
        # its inner frame + canvas take the parent frame's colour (or what is behind it)
        try:
            pf = w._parent_frame
            col = pf.cget("fg_color")
            if not _is_hex(col):
                col = pf.cget("bg_color")
            if _is_hex(col):
                tk.Frame.configure(w, bg=col)
                w._parent_canvas.configure(bg=col)
        except Exception:
            pass
    w.__dict__["_smc_pal_id"] = pal["id"]


def retheme_tree(root, pal: dict, prev_pal: dict, skip_children_of=()) -> None:
    """Re-colour `root` and everything below it."""
    skip = {id(x) for x in skip_children_of}
    stack = [root]
    while stack:
        w = stack.pop()
        try:
            theme_widget(w, pal, prev_pal)
        except Exception:
            pass
        if id(w) in skip:
            continue
        try:
            stack.extend(reversed(w.winfo_children()))
        except Exception:
            pass


_state = {"busy": False, "get_pal": None, "patched": False}
_RUNTIME_PROPS = frozenset(CTK_PROPS) | {"bg_color"}


def _translate_kwargs(w, kwargs: dict, pal: dict) -> dict:
    """Colours the app sets at runtime (hover, selection, flashes ...) are written in the baseline
    look; translate them so they match the active theme instead of flashing dark."""
    out = dict(kwargs)
    orig = applied = None
    pal_vals = {v.upper() for v in pal.values() if _is_hex(v)}
    for prop, val in kwargs.items():
        if prop not in _RUNTIME_PROPS or not _is_hex(val):
            continue
        up = val.upper()
        if orig is None:
            orig = w.__dict__.setdefault("_smc_orig", {})
            applied = w.__dict__.setdefault("_smc_applied", {})
        if up in pal_vals:  # already a colour of this theme (code that reads the palette)
            orig[prop] = classify(up, pal)
            applied[prop] = up
            continue
        mapped = map_hex(up, pal)
        orig[prop] = ("hex", up)
        applied[prop] = mapped.upper()
        out[prop] = mapped
    return out


def tc(color: str) -> str:
    """Translate one baseline colour for the active theme (for code that builds colours by hand,
    e.g. popup menus)."""
    try:
        get = _state["get_pal"]
        if get is None or not _is_hex(color):
            return color
        return map_hex(color, get())
    except Exception:
        return color


class suspend:
    """`with theme_engine.suspend():` - configure() calls inside are NOT translated."""

    def __enter__(self):
        self._was = _state["busy"]
        _state["busy"] = True

    def __exit__(self, *exc):
        _state["busy"] = self._was
        return False


def patch_ctk(get_pal) -> None:
    """Wrap configure() on every customtkinter widget class (once)."""
    ctk, _tk = _mods()
    _state["get_pal"] = get_pal
    if _state["patched"]:
        return
    _state["patched"] = True

    def wrap(fn):
        def configure(self, *args, **kwargs):
            try:
                if kwargs and not _state["busy"]:
                    pal = _state["get_pal"]()
                    if pal["id"] != "nvidia_night":
                        kwargs = _translate_kwargs(self, kwargs, pal)
            except Exception:
                pass
            return fn(self, *args, **kwargs)

        configure._smc_wrapped = True
        return configure

    seen = set()
    for name in dir(ctk):
        cls = getattr(ctk, name, None)
        if not isinstance(cls, type) or cls in seen:
            continue
        seen.add(cls)
        fn = cls.__dict__.get("configure")
        if fn is not None and not getattr(fn, "_smc_wrapped", False) and issubclass(
            cls, (ctk.CTkBaseClass, ctk.CTkScrollableFrame)
        ):
            setattr(cls, "configure", wrap(fn))


def install(root, get_pal) -> None:
    """Colour every widget the first time it appears (cards, pills, popups built later)."""
    ctk, tk = _mods()
    patch_ctk(get_pal)

    def on_map(e) -> None:
        w = e.widget
        try:
            pal = get_pal()
            if w.__dict__.get("_smc_pal_id") == pal["id"]:
                return
            theme_widget(w, pal, pal)
        except Exception:
            pass

    root.bind_all("<Map>", on_map, add="+")

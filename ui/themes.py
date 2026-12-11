"""SMC themes.

Every theme is a small set of *roles* (background ramp, text, accent ...). Dark themes are
generated from a tint + an accent colour so the ramp, contrast and wave colours are always
consistent; the default NVIDIA theme and the light theme are written out by hand.
`ui/theme_engine.py` re-colours the whole interface from these roles.
"""

from __future__ import annotations

import colorsys
from typing import TypedDict


class ThemePalette(TypedDict):
    id: str
    name: str
    mode: str  # "dark" | "light"
    bg_base: str
    bg_sidebar: str
    bg_surface: str
    bg_elevated: str
    bg_hover: str
    border: str
    accent: str
    accent_hover: str
    accent_secondary: str
    accent_soft: str
    accent_text: str
    text_primary: str
    text_secondary: str
    danger: str
    timeline_bg: str
    wave_played: str
    wave_unplayed: str
    wave_inactive: str


# ----------------------------------------------------------------------------- colour helpers
def _rgb(h: str) -> tuple[float, float, float]:
    return int(h[1:3], 16) / 255.0, int(h[3:5], 16) / 255.0, int(h[5:7], 16) / 255.0


def _hex(r: float, g: float, b: float) -> str:
    c = lambda v: max(0, min(255, int(round(v * 255))))
    return "#%02X%02X%02X" % (c(r), c(g), c(b))


def _hls(h: float, l: float, s: float) -> str:
    return _hex(*colorsys.hls_to_rgb(h % 1.0, max(0.0, min(1.0, l)), max(0.0, min(1.0, s))))


def mix(a: str, b: str, t: float) -> str:
    """Blend colour a toward b by t (0..1); both '#RRGGBB'."""
    try:
        ar, ag, ab = _rgb(a)
        br, bg, bb = _rgb(b)
        return _hex(ar + (br - ar) * t, ag + (bg - ag) * t, ab + (bb - ab) * t)
    except Exception:
        return a


def _lum(h: str) -> float:
    def lin(v: float) -> float:
        return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4

    r, g, b = _rgb(h)
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)


def _contrast(a: str, b: str) -> float:
    la, lb = sorted((_lum(a), _lum(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


def _neon(tid: str, name: str, hue: float, sat: float, accent: str, secondary: str) -> ThemePalette:
    """Dark neon theme: a deep, slightly saturated night tint + one bright accent."""
    base = _hls(hue, 0.060, sat)
    sidebar = _hls(hue, 0.082, sat)
    surface = _hls(hue, 0.104, sat)
    elevated = _hls(hue, 0.145, sat)
    hover = _hls(hue, 0.190, sat)
    text2 = _hls(hue, 0.70, min(0.30, sat * 0.8))
    ink = _hls(hue, 0.05, min(0.6, sat))
    atext = ink if _contrast(accent, ink) >= _contrast(accent, "#FFFFFF") else "#FFFFFF"
    return {
        "id": tid, "name": name, "mode": "dark",
        "bg_base": base, "bg_sidebar": sidebar, "bg_surface": surface,
        "bg_elevated": elevated, "bg_hover": hover,
        "border": _hls(hue, 0.215, sat * 0.9),
        "accent": accent,
        "accent_hover": mix(accent, "#FFFFFF", 0.18),   # neon: hover gets brighter, not darker
        "accent_secondary": secondary,
        "accent_soft": mix(surface, accent, 0.24),
        "accent_text": atext,
        "text_primary": _hls(hue, 0.965, min(0.45, sat)),
        "text_secondary": text2,
        "danger": "#FF4D6A",
        "timeline_bg": _hls(hue, 0.078, sat),
        "wave_played": mix(accent, "#FFFFFF", 0.20),
        "wave_unplayed": mix(accent, base, 0.55),
        "wave_inactive": mix(hover, text2, 0.18),
    }


# The look the interface code was originally drawn in. NOT offered to users: the theme engine
# uses it as the reference palette it translates from.
BASELINE: ThemePalette = {
    "id": "nvidia_night", "name": "Baseline", "mode": "dark",
    "bg_base": "#141416", "bg_sidebar": "#1B1B1E", "bg_surface": "#202024",
    "bg_elevated": "#2A2A2F", "bg_hover": "#34343A", "border": "#323238",
    "accent": "#76B900", "accent_hover": "#5E9400", "accent_secondary": "#2DD4BF",
    "accent_soft": "#24360E", "accent_text": "#0E1703",
    "text_primary": "#F5F5F7", "text_secondary": "#A1A1AA", "danger": "#EF4444",
    "timeline_bg": "#18181C", "wave_played": "#A3E635", "wave_unplayed": "#5B8E14",
    "wave_inactive": "#424554",
}

# Five neon themes. Order = order in Settings > Look.
THEMES: dict[str, ThemePalette] = {
    "cyber_neon": _neon("cyber_neon", "Cyber Neon", 0.645, 0.42, "#19E6FF", "#FF2BD6"),
    "sakura_pink": _neon("sakura_pink", "Neon Pink", 0.915, 0.40, "#FF4FA3", "#22D3EE"),
    "ultraviolet": _neon("ultraviolet", "Ultraviolet", 0.745, 0.42, "#A06BFF", "#FF5CC8"),
    "matcha": _neon("matcha", "Matcha", 0.255, 0.20, "#A8D672", "#F2C879"),
    "inferno": _neon("inferno", "Inferno", 0.035, 0.38, "#FF8A3D", "#FF3D7F"),
}

DEFAULT_THEME_ID = "cyber_neon"
_ACTIVE_THEME_ID = DEFAULT_THEME_ID


def get_theme(theme_id: str | None = None) -> ThemePalette:
    tid = (theme_id or _ACTIVE_THEME_ID or DEFAULT_THEME_ID).strip()
    return THEMES.get(tid, THEMES[DEFAULT_THEME_ID])


def set_active_theme(theme_id: str | None) -> ThemePalette:
    global _ACTIVE_THEME_ID
    pal = get_theme(theme_id)
    _ACTIVE_THEME_ID = pal["id"]
    return pal

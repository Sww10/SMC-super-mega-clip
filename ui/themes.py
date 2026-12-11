"""Curated multi-color designer themes for SMC (Super Mega Clip)."""

from __future__ import annotations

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


THEMES: dict[str, ThemePalette] = {
    "nvidia_night": {
        "id": "nvidia_night",
        "name": "NVIDIA Midnight",
        "mode": "dark",
        "bg_base": "#141416",
        "bg_sidebar": "#1B1B1E",
        "bg_surface": "#202024",
        "bg_elevated": "#2A2A2F",
        "bg_hover": "#34343A",
        "border": "#323238",
        "accent": "#76B900",
        "accent_hover": "#5E9400",
        "accent_secondary": "#2DD4BF",
        "accent_soft": "#24360E",
        "accent_text": "#0E1703",
        "text_primary": "#F5F5F7",
        "text_secondary": "#A1A1AA",
        "danger": "#EF4444",
        "timeline_bg": "#18181C",
        "wave_played": "#A3E635",
        "wave_unplayed": "#5B8E14",
        "wave_inactive": "#424554",
    },
    "medal_carbon": {
        "id": "medal_carbon",
        "name": "Medal Gold & Carbon",
        "mode": "dark",
        "bg_base": "#0E0F13",
        "bg_sidebar": "#14161D",
        "bg_surface": "#1B1E27",
        "bg_elevated": "#252936",
        "bg_hover": "#313647",
        "border": "#2E3342",
        "accent": "#F5B82E",
        "accent_hover": "#D99B16",
        "accent_secondary": "#FB923C",
        "accent_soft": "#3B2D10",
        "accent_text": "#181102",
        "text_primary": "#F8FAFC",
        "text_secondary": "#94A3B8",
        "danger": "#EF4444",
        "timeline_bg": "#13151C",
        "wave_played": "#FCD34D",
        "wave_unplayed": "#B47B14",
        "wave_inactive": "#3C4252",
    },
    "sakura_pink": {
        "id": "sakura_pink",
        "name": "Sakura Pink & Velvet",
        "mode": "dark",
        "bg_base": "#151019",
        "bg_sidebar": "#1C1422",
        "bg_surface": "#231A2B",
        "bg_elevated": "#30233B",
        "bg_hover": "#3E2E4C",
        "border": "#3E2E4A",
        "accent": "#EC4899",
        "accent_hover": "#DB2777",
        "accent_secondary": "#C084FC",
        "accent_soft": "#3D1831",
        "accent_text": "#FFFFFF",
        "text_primary": "#FDF2F8",
        "text_secondary": "#C4B5CD",
        "danger": "#FB7185",
        "timeline_bg": "#1A1321",
        "wave_played": "#F472B6",
        "wave_unplayed": "#9D2B6B",
        "wave_inactive": "#4A3A57",
    },
    "snow_white": {
        "id": "snow_white",
        "name": "Snow White (Light)",
        "mode": "light",
        "bg_base": "#F2F4F8",
        "bg_sidebar": "#E7EAF1",
        "bg_surface": "#FFFFFF",
        "bg_elevated": "#EDF0F7",
        "bg_hover": "#DCE2EE",
        "border": "#D1D8E6",
        "accent": "#2563EB",
        "accent_hover": "#1D4ED8",
        "accent_secondary": "#0EA5E9",
        "accent_soft": "#DBEAFE",
        "accent_text": "#FFFFFF",
        "text_primary": "#0F172A",
        "text_secondary": "#475569",
        "danger": "#DC2626",
        "timeline_bg": "#E9EDF5",
        "wave_played": "#2563EB",
        "wave_unplayed": "#93C5FD",
        "wave_inactive": "#CBD5E1",
    },
    "cyber_neon": {
        "id": "cyber_neon",
        "name": "Cyberpunk Neon",
        "mode": "dark",
        "bg_base": "#0B0D19",
        "bg_sidebar": "#111426",
        "bg_surface": "#171B33",
        "bg_elevated": "#212747",
        "bg_hover": "#2B335C",
        "border": "#2A3256",
        "accent": "#06B6D4",
        "accent_hover": "#0891B2",
        "accent_secondary": "#F43F5E",
        "accent_soft": "#0D3342",
        "accent_text": "#04161B",
        "text_primary": "#ECFEFF",
        "text_secondary": "#94A3C8",
        "danger": "#F43F5E",
        "timeline_bg": "#101324",
        "wave_played": "#22D3EE",
        "wave_unplayed": "#0E7490",
        "wave_inactive": "#334155",
    },
    "royal_amethyst": {
        "id": "royal_amethyst",
        "name": "Royal Violet & Gold",
        "mode": "dark",
        "bg_base": "#100E1B",
        "bg_sidebar": "#171426",
        "bg_surface": "#1E1A32",
        "bg_elevated": "#2A2445",
        "bg_hover": "#362F59",
        "border": "#362E57",
        "accent": "#8B5CF6",
        "accent_hover": "#7C3AED",
        "accent_secondary": "#FBBF24",
        "accent_soft": "#2E1F5E",
        "accent_text": "#FFFFFF",
        "text_primary": "#F5F3FF",
        "text_secondary": "#B6B0D2",
        "danger": "#FB7185",
        "timeline_bg": "#141122",
        "wave_played": "#A78BFA",
        "wave_unplayed": "#5B3DA6",
        "wave_inactive": "#3E365C",
    },
    "matcha_studio": {
        "id": "matcha_studio",
        "name": "Matcha Espresso",
        "mode": "dark",
        "bg_base": "#121512",
        "bg_sidebar": "#181C18",
        "bg_surface": "#1E241E",
        "bg_elevated": "#283028",
        "bg_hover": "#333E33",
        "border": "#313D31",
        "accent": "#84CC16",
        "accent_hover": "#65A30D",
        "accent_secondary": "#FACC15",
        "accent_soft": "#283812",
        "accent_text": "#0F1704",
        "text_primary": "#F4F7F2",
        "text_secondary": "#A5B4A1",
        "danger": "#EF4444",
        "timeline_bg": "#161A16",
        "wave_played": "#BEF264",
        "wave_unplayed": "#598319",
        "wave_inactive": "#3F4A3E",
    },
    "crimson_esports": {
        "id": "crimson_esports",
        "name": "Crimson Esports",
        "mode": "dark",
        "bg_base": "#101012",
        "bg_sidebar": "#171619",
        "bg_surface": "#1F1D21",
        "bg_elevated": "#2B272D",
        "bg_hover": "#38323B",
        "border": "#383036",
        "accent": "#EF4444",
        "accent_hover": "#DC2626",
        "accent_secondary": "#F97316",
        "accent_soft": "#3D1618",
        "accent_text": "#FFFFFF",
        "text_primary": "#FAFAFA",
        "text_secondary": "#B3A8AC",
        "danger": "#F87171",
        "timeline_bg": "#151417",
        "wave_played": "#F87171",
        "wave_unplayed": "#991B1B",
        "wave_inactive": "#463E44",
    },
    "arctic_ocean": {
        "id": "arctic_ocean",
        "name": "Arctic Ocean",
        "mode": "dark",
        "bg_base": "#0B131E",
        "bg_sidebar": "#101B2B",
        "bg_surface": "#152336",
        "bg_elevated": "#1D304A",
        "bg_hover": "#263F60",
        "border": "#243955",
        "accent": "#38BDF8",
        "accent_hover": "#0284C7",
        "accent_secondary": "#34D399",
        "accent_soft": "#10324A",
        "accent_text": "#051923",
        "text_primary": "#F0F9FF",
        "text_secondary": "#94B3CC",
        "danger": "#FB7185",
        "timeline_bg": "#0E1724",
        "wave_played": "#7DD3FC",
        "wave_unplayed": "#0E6B99",
        "wave_inactive": "#314661",
    },
    "sunset_peach": {
        "id": "sunset_peach",
        "name": "Sunset Coral",
        "mode": "dark",
        "bg_base": "#161113",
        "bg_sidebar": "#1E171A",
        "bg_surface": "#261D21",
        "bg_elevated": "#34272D",
        "bg_hover": "#42323A",
        "border": "#423038",
        "accent": "#FB7185",
        "accent_hover": "#F43F5E",
        "accent_secondary": "#F59E0B",
        "accent_soft": "#451A25",
        "accent_text": "#FFFFFF",
        "text_primary": "#FFF1F2",
        "text_secondary": "#CCB0B6",
        "danger": "#EF4444",
        "timeline_bg": "#1B1417",
        "wave_played": "#FDA4AF",
        "wave_unplayed": "#BE123C",
        "wave_inactive": "#523F45",
    },
}

DEFAULT_THEME_ID = "nvidia_night"
_ACTIVE_THEME_ID = DEFAULT_THEME_ID


def get_theme(theme_id: str | None = None) -> ThemePalette:
    tid = (theme_id or _ACTIVE_THEME_ID or DEFAULT_THEME_ID).strip()
    return THEMES.get(tid, THEMES[DEFAULT_THEME_ID])


def set_active_theme(theme_id: str | None) -> ThemePalette:
    global _ACTIVE_THEME_ID
    pal = get_theme(theme_id)
    _ACTIVE_THEME_ID = pal["id"]
    return pal


def mix(a: str, b: str, t: float) -> str:
    """Blend colour a toward b by t (0..1); both '#RRGGBB'."""
    try:
        ar, ag, ab = (int(a[i:i + 2], 16) for i in (1, 3, 5))
        br, bg, bb = (int(b[i:i + 2], 16) for i in (1, 3, 5))
        return "#%02X%02X%02X" % (
            round(ar + (br - ar) * t), round(ag + (bg - ag) * t), round(ab + (bb - ab) * t)
        )
    except Exception:
        return a

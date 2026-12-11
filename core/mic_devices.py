"""Enumerate active WASAPI capture devices (microphones) for the Settings picker."""
from __future__ import annotations


def list_microphones() -> list[tuple[str, str]]:
    """Return [(endpoint_id, friendly_name), ...] for active capture devices.
    Empty list if enumeration is not possible (never raises)."""
    out: list[tuple[str, str]] = []
    try:
        import comtypes
        from comtypes import CLSCTX_ALL
        from pycaw.constants import CLSID_MMDeviceEnumerator
        from pycaw.pycaw import AudioUtilities, IMMDeviceEnumerator

        comtypes.CoInitialize()
        try:
            en = comtypes.CoCreateInstance(
                CLSID_MMDeviceEnumerator, IMMDeviceEnumerator, CLSCTX_ALL)
            # dataflow 1 = eCapture, state 1 = DEVICE_STATE_ACTIVE
            col = en.EnumAudioEndpoints(1, 1)
            for i in range(col.GetCount()):
                try:
                    dev = col.Item(i)
                    dev_id = dev.GetId()
                    name = ""
                    try:
                        name = AudioUtilities.CreateDevice(dev).FriendlyName or ""
                    except Exception:
                        pass
                    out.append((dev_id, name or f"Microphone {i + 1}"))
                except Exception:
                    continue
        finally:
            try:
                comtypes.CoUninitialize()
            except Exception:
                pass
    except Exception:
        return []
    return out

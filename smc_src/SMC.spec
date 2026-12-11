# -*- mode: python ; coding: utf-8 -*-
from PyInstaller.utils.hooks import collect_all

datas = [('C:/Users/osvma/OneDrive/المستندات/برنامج تصوير وحساب اوقات البي سي/notification_sound.wav', '.'), ('C:/Users/osvma/OneDrive/المستندات/برنامج تصوير وحساب اوقات البي سي/notification_sound_silent.wav', '.'), ('C:/Users/osvma/OneDrive/المستندات/برنامج تصوير وحساب اوقات البي سي/obs_scripts/obs_clipvault_bridge.lua', 'obs_scripts')]
binaries = []
hiddenimports = ['pystray._win32', 'pynvml', 'requests']
tmp_ret = collect_all('customtkinter')
datas += tmp_ret[0]; binaries += tmp_ret[1]; hiddenimports += tmp_ret[2]
tmp_ret = collect_all('imageio_ffmpeg')
datas += tmp_ret[0]; binaries += tmp_ret[1]; hiddenimports += tmp_ret[2]
tmp_ret = collect_all('pycaw')
datas += tmp_ret[0]; binaries += tmp_ret[1]; hiddenimports += tmp_ret[2]


a = Analysis(
    ['C:/Users/osvma/OneDrive/المستندات/برنامج تصوير وحساب اوقات البي سي/main.py'],
    pathex=[],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=['torch', 'torchvision', 'torchaudio', 'ultralytics', 'onnx', 'onnxruntime', 'matplotlib', 'scipy', 'sympy', 'polars', 'fitz', 'pypdf', 'reportlab', 'xhtml2pdf', 'discord', 'bettercam', 'mss'],
    noarchive=False,
    optimize=0,
)
pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name='SMC',
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=True,
    console=False,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
    version='C:/Users/osvma/OneDrive/المستندات/برنامج تصوير وحساب اوقات البي سي/smc_version_info.txt',
    icon=['C:/Users/osvma/OneDrive/المستندات/برنامج تصوير وحساب اوقات البي سي/assets/smc.ico'],
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=True,
    upx_exclude=[],
    name='SMC',
)

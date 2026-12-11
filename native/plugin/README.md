# SMC native 4-track audio plugin

`smc-audio-sources.dll` is an OBS module. It adds one source type, `smc_audio_track`
(track 1 Game, 2 Discord, 3 Mic, 4 Other). SMC's scene uses four of them with the same
source names as before (`Game Audio`, `Discord Audio`, `Mic/Aux`, `Other Apps Audio`) and
the same mixer bitmasks (1, 2, 4, 8), so the existing mixer, RNNoise filter, recording
tracks and Instant Replay keep working.

STATUS: written but never compiled (authored without a Windows SDK). Expect a few compile
errors on the first build; send them back and they get fixed.

## Build (Visual Studio 2022, x64 Native Tools prompt)

1. Get the OBS headers for the SAME version as your bundled engine (the OBS log says 33.0.1):

       git clone --branch 33.0.1 --depth 1 https://github.com/obsproject/obs-studio C:\src\obs-studio

2. Make an import library from your bundled obs.dll:

       native\plugin\make_obs_lib.bat "<project>\_engine\obs\bin\64bit\obs.dll" C:\src\obs-lib

3. Build:

       cd native\plugin
       cmake -S . -B build -A x64 -DOBS_SOURCE_DIR=C:/src/obs-studio -DOBS_LIB=C:/src/obs-lib/obs.lib
       cmake --build build --config Release

4. Install. OBS runs with `--only-bundled-plugins` ("Third-party plugins disabled" in its log),
   so the DLL goes next to the other bundled modules:

       <project>\_engine\obs\core\smc-audio-sources\smc-audio-sources.dll

   (`scripts/prepare_obs_engine.py` copies it there automatically from `native/plugin/build/Release`.)

5. Restart SMC. On start, `core/audio_engine.py` converts the scene to the native sources.
   Check `_engine\obs\config\obs-studio\logs\*.txt` for `[smc-audio] module loaded`.
   If OBS does not load it from `core\`, also try `obs-plugins\64bit\`.

To go back to the old capture at any time: set `"audio_mode": "legacy"` in the SMC settings file,
or delete the DLL. The scene is converted back automatically.

## Control files (folder `_engine\obs\config\obs-studio\smc_audio\`)

- `config.ini`  written by Python: game_exe, mic ("default"/"off"/endpoint id), gain1..4, mute1..4,
  exclude_exes, discord_exes, other_enabled.
- `status.json` written by the plugin every 500 ms: per track state
  (OK / WAITING_FOR_SOURCE / FAILED / UNSUPPORTED / DISABLED), level in dB, sources, HRESULTs.

## Known limits (by design of Windows, not bugs)

- Windows system sounds have no capturable process, so they are not in Track 4.
- If a game's voice chat runs inside the game process, it cannot be separated from game audio.
- Apps whose process tree contains the game, Discord or SMC (e.g. Steam, Explorer) are not
  captured in Track 4 (reported under `skipped` in status.json) so nothing is ever duplicated.
- Adding a new app's audio can take up to ~200 ms to start (session discovery interval).
- Process loopback needs Windows 10 build 19041+; below that the track reports UNSUPPORTED.

"""Create obs.lib (import library) from obs.dll. Run inside a VS x64 developer environment.
usage: python make_obs_lib.py <obs.dll> <outdir>
"""
import re
import subprocess
import sys
from pathlib import Path

dll, out = Path(sys.argv[1]), Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)
txt = subprocess.run(["dumpbin", "/exports", str(dll)], capture_output=True, text=True).stdout
names = []
for line in txt.splitlines():
    m = re.match(r"^\s+\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]{8}\s+(\S+)", line)
    if m:
        names.append(m.group(1))
if not names:
    print("[FAIL] no exports found; dumpbin output was:\n" + txt[:2000].encode("ascii","replace").decode())
    sys.exit(1)
(out / "obs.def").write_text("LIBRARY obs\nEXPORTS\n" + "\n".join(names) + "\n")
r = subprocess.run(["lib", "/nologo", f"/def:{out / 'obs.def'}", "/machine:x64", f"/out:{out / 'obs.lib'}"])
print(f"{len(names)} exports -> obs.lib rc={r.returncode}")
sys.exit(r.returncode)

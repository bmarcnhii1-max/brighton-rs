import sys
import zipfile
from pathlib import Path, PurePosixPath

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from windows import runtime_dll


DESKTOP = {"brighton-desktop.exe", "libegl.dll", "libglesv2.dll"}
# the CLI tools are Rust binaries; when either is packaged both are required
TOOLS = {"brightoniosprep.exe", "brightondisktool.exe"}


def check(archive):
    runtime = set()
    with zipfile.ZipFile(archive) as package:
        for entry in package.namelist():
            path = PurePosixPath(entry.replace("\\", "/").lower())
            if len(path.parts) < 3 or path.parts[1] != "runtime":
                continue
            if path.suffix == ".dll" and not runtime_dll(path.name):
                raise ValueError(f"unexpected Windows runtime dependency: {entry}")
            if len(path.parts) == 3:
                runtime.add(path.name)
    required = set(DESKTOP)
    if TOOLS & runtime:
        required |= TOOLS
    missing = required - runtime
    if missing:
        raise ValueError(f"missing Windows runtime files: {sorted(missing)}")


if __name__ == "__main__":
    check(sys.argv[1])

"""Run the installed Proton with working xattrs during legacy Steam Cloud migration."""
import os
from pathlib import Path
import runpy
import shutil
import sys


def prefix_copystat(guest, device):
    original = shutil.copystat

    def alias(path):
        path = Path(path)
        if not path.is_relative_to(guest) or ".." in path.parts:
            return path
        other = device / path.relative_to(guest)
        if not os.path.samestat(path.lstat(), other.lstat()):
            raise OSError("Steam prefix alias changed")
        return other

    def copystat(src, dst, *, follow_symlinks=True):
        # Guest opens work, but listxattr on /opt/steam can report ENOENT.
        # Only Proton's no-follow copies within this prefix need device paths.
        if not follow_symlinks and Path(src).is_relative_to(guest) and Path(dst).is_relative_to(guest):
            src, dst = alias(src), alias(dst)
        return original(src, dst, follow_symlinks=follow_symlinks)

    return copystat


if __name__ == "__main__":
    guest = Path(os.environ["STEAM_COMPAT_DATA_PATH"])
    device = Path(sys.argv.pop(1))
    if not guest.samefile(device):
        sys.exit("lunet-proton-arm64: Steam prefix mismatch")
    shutil.copystat = prefix_copystat(guest, device)
    sys.argv[0] = str(Path(__file__).with_name("proton"))
    runpy.run_path(sys.argv[0], run_name="__main__")

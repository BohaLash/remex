import shutil
import subprocess

from .errors import DistutilsExecError


def find_executable(executable, path=None):
    return shutil.which(executable, path=path)


def spawn(cmd, search_path=1, verbose=0, dry_run=0):
    if not dry_run and subprocess.call(cmd) != 0:
        raise DistutilsExecError("command %r failed" % cmd[0])

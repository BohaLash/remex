import os
import shutil


def mkpath(name, mode=0o777, verbose=1, dry_run=0):
    os.makedirs(name, mode, exist_ok=True)
    return [name]


def copy_tree(src, dst, preserve_mode=1, preserve_times=1, preserve_symlinks=0, update=0, verbose=1, dry_run=0):
    copy = shutil.copy2 if preserve_times else shutil.copy
    shutil.copytree(src, dst, symlinks=bool(preserve_symlinks), copy_function=copy, dirs_exist_ok=True)
    return [os.path.join(folder, f) for folder, _, files in os.walk(dst) for f in files]


def remove_tree(directory, verbose=1, dry_run=0):
    shutil.rmtree(directory, ignore_errors=True)

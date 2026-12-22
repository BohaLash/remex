import os
import shutil


def copy_file(src, dst, *_, **__):
    if os.path.isdir(dst):
        dst = os.path.join(dst, os.path.basename(src))
    shutil.copy2(src, dst)
    return dst, 1


def move_file(src, dst, *_, **__):
    return shutil.move(src, dst)

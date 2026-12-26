"""Where parts of Python are."""

import sys
import sysconfig

PREFIX, EXEC_PREFIX = sys.prefix, sys.exec_prefix
get_config_var, get_config_vars = sysconfig.get_config_var, sysconfig.get_config_vars


def get_python_lib(plat_specific=False, standard_lib=False, prefix=None):
    name = ("plat" if plat_specific else "") + "stdlib" if standard_lib else "platlib" if plat_specific else "purelib"
    return sysconfig.get_path(name, vars={"base": prefix, "platbase": prefix} if prefix else None)


def get_python_inc(plat_specific=False, prefix=None):
    return sysconfig.get_path("platinclude" if plat_specific else "include")


def get_python_version():
    return "%d.%d" % sys.version_info[:2]

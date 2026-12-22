"""Conditions for versions, such as `name (>=1.0, <2.0)`."""

import operator
import re

from .version import LooseVersion

COMPARE = {
    "<": operator.lt,
    "<=": operator.le,
    "==": operator.eq,
    ">": operator.gt,
    ">=": operator.ge,
    "!=": operator.ne,
}


class VersionPredicate:
    def __init__(self, text):
        m = re.match(r"\s*([A-Za-z_][\w.]*)\s*(?:\((.*)\))?\s*$", text, re.S)
        if not m:
            raise ValueError("bad package name in %r" % text)
        self.name, self.pred = m[1], []
        for part in (m[2] or "").split(",") if m[2] else ():
            p = re.match(r"\s*(<=|>=|<|>|!=|==)\s*([^\s,]+)\s*$", part)
            if not p:
                raise ValueError("bad package restriction syntax: %r" % part)
            self.pred.append((p[1], LooseVersion(p[2])))

    def satisfied_by(self, version):
        return all(COMPARE[op](LooseVersion(str(version)), known) for op, known in self.pred)

    def __str__(self):
        rules = ", ".join("%s %s" % (op, version) for op, version in self.pred)
        return "%s (%s)" % (self.name, rules) if rules else self.name

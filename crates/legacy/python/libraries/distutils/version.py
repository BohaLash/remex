import re


class Version:
    def __init__(self, vstring=None):
        if vstring:
            self.parse(vstring)

    def __repr__(self):
        return "%s (%r)" % (type(self).__name__, str(self))

    def __str__(self):
        return self.vstring

    def _other(self, other):
        return type(self)(other) if isinstance(other, str) else other

    def __eq__(self, other):
        return self.version == self._other(other).version

    def __lt__(self, other):
        return self.version < self._other(other).version

    def __gt__(self, other):
        return self.version > self._other(other).version

    def __le__(self, other):
        return not self > other

    def __ge__(self, other):
        return not self < other


class LooseVersion(Version):
    component_re = re.compile(r"(\d+ | [a-z]+ | \.)", re.VERBOSE)

    def parse(self, vstring):
        self.vstring = vstring
        parts = [x for x in self.component_re.split(vstring) if x and x != "."]
        self.version = [int(x) if x.isdigit() else x for x in parts]


class StrictVersion(Version):
    version_re = re.compile(r"^(\d+) \. (\d+) (\. (\d+))? ([ab](\d+))?$", re.VERBOSE | re.ASCII)

    def parse(self, vstring):
        m = self.version_re.match(vstring)
        if not m:
            raise ValueError("invalid version number '%s'" % vstring)
        major, minor, patch, pre, number = m.group(1, 2, 4, 5, 6)
        self.vstring = vstring
        # What comes before a release is smaller than it.
        self.version = (int(major), int(minor), int(patch or 0)), (pre[0], int(number)) if pre else ("z", 0)

"""Methods that text and lists had, as functions: `x.decode(y)` becomes
`_remex_decode(x, y)`, which `remex_python2` offers."""

from fissix import fixer_base
from fissix.fixer_util import Call, Comma, Name, syms

NAMES = {"decode", "encode", "sort"}


class FixMethods(fixer_base.BaseFix):
    BM_compatible = True
    # The innermost calls come first, so that the outer ones find them changed.
    order = "post"
    run_order = 1
    PATTERN = "power< any+ trailer< '.' ('decode' | 'encode' | 'sort') > trailer< '(' any* ')' > any* >"

    def transform(self, node, results):
        parts = [p.clone() for p in node.children]
        before = node.prefix
        i = 1
        while i + 1 < len(parts):
            method, call = parts[i], parts[i + 1]
            if not is_method(method) or call.type != syms.trailer or str(call.children[0]) != "(":
                i += 1
                continue
            given = [p.clone() for p in call.children[1:-1]]
            name = method.children[1].value
            if name == "sort" and not given:
                i += 2
                continue
            parts[0].prefix = ""
            it = parts[0] if i == 1 else self.node(parts[:i])
            made = Call(Name("_remex_" + name), [it] + ([Comma()] + spaced(given) if given else []))
            parts = made.children + parts[i + 2 :]
            for p in parts:
                p.parent = None
            i = 2
        new = self.node(parts)
        new.prefix = before
        return new if str(new) != str(node) else None

    def node(self, parts):
        from fissix.pytree import Node

        for p in parts:
            p.parent = None
        return Node(syms.power, parts)


def is_method(part):
    return part.type == syms.trailer and str(part.children[0]) == "." and part.children[1].value in NAMES


def spaced(given):
    given[0].prefix = given[0].prefix or " "
    return given

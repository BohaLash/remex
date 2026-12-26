"""Whole numbers divided by whole numbers were whole numbers."""

from fissix import fixer_base
from fissix.fixer_util import Call, Comma, Name, syms
from fissix.pgen2 import token
from fissix.pytree import Leaf, Node


class FixDivision(fixer_base.BaseFix):
    order = "post"
    PATTERN = "term< any+ > | expr_stmt< target=any sign='/=' value=any >"

    def transform(self, node, results):
        if "sign" not in results and all(str(p).strip() != "/" for p in node.children[1::2]):
            return None
        root = node
        while root.parent:
            root = root.parent
        if "division" in getattr(root, "future_features", ()):
            return None
        if "sign" in results:
            target, value = results["target"].clone(), results["value"].clone()
            target.prefix = value.prefix = ""
            made = Call(Name("_remex_divide", prefix=" "), [target, Comma(), value])
            return Node(syms.expr_stmt, [results["target"].clone(), Leaf(token.EQUAL, "=", prefix=" "), made])
        before = node.prefix
        left = [node.children[0].clone()]
        rest = [p.clone() for p in node.children[1:]]
        for sign, right in zip(rest[::2], rest[1::2]):
            if str(sign).strip() != "/":
                left += [sign, right]
                continue
            it = left[0] if len(left) == 1 else Node(syms.term, left)
            it.prefix = ""
            right.prefix = " "
            left = [Call(Name("_remex_divide"), [it, Comma(), right])]
        new = left[0] if len(left) == 1 else Node(syms.term, left)
        new.prefix = before
        return new

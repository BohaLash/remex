"""`unicode(x, "utf-8")`, which is not the same as `str` with more arguments."""

from fissix import fixer_base
from fissix.fixer_util import Name


class FixCalls(fixer_base.BaseFix):
    BM_compatible = True
    run_order = 1
    PATTERN = "power< name='unicode' trailer< '(' arglist< any+ > ')' > any* >"

    def transform(self, node, results):
        name = results["name"]
        name.replace(Name("_remex_decode", prefix=name.prefix))

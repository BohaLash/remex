"""The errors of Python, which are always there."""

import builtins

globals().update({k: v for k, v in vars(builtins).items() if isinstance(v, type) and issubclass(v, BaseException)})
StandardError = Exception

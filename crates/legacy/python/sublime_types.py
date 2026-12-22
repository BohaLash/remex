"""Names for types that plugins use in annotations."""

from typing import Any, Dict, List, Optional, Tuple, Union

from sublime import CompletionItem

DIP = float
Vector = Tuple[DIP, DIP]
Point = int
Value = Union[bool, str, int, float, List[Any], Dict[str, Any], None]
CommandArgs = Optional[Dict[str, Value]]
Kind = Tuple[int, str, str]
Event = Dict[str, Value]
CompletionValue = Union[str, Tuple[str, str], CompletionItem]

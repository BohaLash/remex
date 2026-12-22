import re

rex = re.compile(r"""\b(?:(?:https?|ftp|file)://|www\.)[^\s<>"'`{}|\\^]*[^\s<>"'`{}|\\^.,;:!?)\]]""", re.IGNORECASE)

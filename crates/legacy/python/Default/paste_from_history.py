class ClipboardHistory:
    """The editor keeps what its own commands copy. This is for other text."""

    LIST_LIMIT = 15

    def __init__(self):
        self.storage = []

    def push_text(self, text):
        if text:
            self.storage = [text] + [t for t in self.storage if t != text][: self.LIST_LIMIT - 1]

    def get(self):
        return list(self.storage)

    def empty(self):
        return not self.storage


g_clipboard_history = ClipboardHistory()

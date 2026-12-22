class JumpHistory:
    """The editor keeps the places itself, for each window."""

    def push_selection(self, view):
        if view.is_valid():
            view.run_command("add_jump_record", {"selection": [[r.a, r.b] for r in view.sel()]})


_history = JumpHistory()


def get_jump_history(window_id):
    return _history


def get_jump_history_for_view(view):
    return _history

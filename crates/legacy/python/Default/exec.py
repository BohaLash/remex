import sublime_plugin


class ExecCommand(sublime_plugin.WindowCommand):
    """Runs a build. The editor does that itself."""

    def run(self, **args):
        self.window.run_command("exec", args)

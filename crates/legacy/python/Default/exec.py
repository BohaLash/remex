import codecs
import os
import signal
import subprocess
import sys
import threading
import time

import sublime
import sublime_plugin


class ProcessListener:
    """Hears about a process, on another thread."""

    def on_data(self, proc, data):
        pass

    def on_finished(self, proc):
        pass


class AsyncProcess:
    """A program whose output goes to a listener once `start` was called."""

    def __init__(self, cmd, shell_cmd, env, listener, path="", shell=False):
        if not cmd and not shell_cmd:
            raise ValueError("shell_cmd or cmd is required")
        self.listener = listener
        self.killed = False
        self.start_time = time.time()
        all_env = dict(os.environ)
        if path:
            all_env["PATH"] = os.path.expandvars(path)
        all_env.update((k, os.path.expandvars(v)) for k, v in (env or {}).items())
        if shell_cmd:
            windows = sys.platform == "win32"
            cmd, shell = (shell_cmd, True) if windows else (["/usr/bin/env", "bash", "-l", "-c", shell_cmd], False)
        self.proc = subprocess.Popen(
            cmd,
            env=all_env,
            shell=shell,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            # The children of the program can be stopped with it.
            start_new_session=True,
        )

    def start(self):
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        decoder = codecs.getincrementaldecoder(getattr(self.listener, "encoding", "utf-8"))("replace")
        while True:
            data = os.read(self.proc.stdout.fileno(), 1 << 16)
            text = decoder.decode(data, final=not data).replace("\r\n", "\n").replace("\r", "\n")
            if text and not self.killed:
                self.listener.on_data(self, text)
            if not data:
                break
        self.proc.stdout.close()
        self.proc.wait()
        if not self.killed:
            self.listener.on_finished(self)

    def kill(self):
        if self.killed:
            return
        self.killed = True
        try:
            if sys.platform == "win32":
                self.proc.kill()
            else:
                os.killpg(self.proc.pid, signal.SIGTERM)
        except OSError:
            pass
        self.listener = ProcessListener()

    def poll(self):
        """Is it still running?"""
        return self.proc.poll() is None

    def exit_code(self):
        return self.proc.poll()


class ExecCommand(sublime_plugin.WindowCommand, ProcessListener):
    """Runs a build for plugins that change how that goes. The builds of others
    are done by the editor itself."""

    OUTPUT_LIMIT = 2**27

    def __init__(self, window):
        super().__init__(window)
        self.proc = self.output_view = None
        self.quiet, self.encoding, self.debug_text = False, "utf-8", ""
        self.errs_by_file, self.annotation_sets_by_buffer = {}, {}
        self.show_errors_inline = False

    def run(
        self, cmd=None, shell_cmd=None, file_regex="", line_regex="", working_dir="", encoding="utf-8", env=None,
        quiet=False, kill=False, kill_previous=False, update_annotations_only=False, word_wrap=True,
        syntax="Packages/Text/Plain text.tmLanguage", **options,
    ):
        if update_annotations_only:
            return
        if self.proc and (kill or kill_previous):
            self.proc.kill()
            self.proc = None
            if kill:
                self.write("[Cancelled]")
        if kill:
            return
        view = self.window.active_view()
        if not working_dir and view and view.file_name():
            working_dir = os.path.dirname(view.file_name())
        self.output_view = self.window.create_output_panel("exec")
        settings = {
            "result_file_regex": file_regex, "result_line_regex": line_regex, "result_base_dir": working_dir,
            "word_wrap": word_wrap, "line_numbers": False, "gutter": False, "scroll_past_end": False,
        }
        self.output_view.settings().update(settings)
        self.output_view.assign_syntax(syntax)
        self.encoding, self.quiet = encoding, quiet
        if sublime.load_settings("Preferences.sublime-settings").get("show_panel_on_build", True):
            self.window.run_command("show_panel", {"panel": "output.exec"})
        all_env = dict((view and view.settings().get("build_env")) or {}, **(env or {}))
        command = shell_cmd or (cmd if isinstance(cmd, str) else " ".join(cmd or ()))
        path = os.path.expandvars(all_env.get("PATH") or os.environ.get("PATH", ""))
        kind = "shell_cmd" if shell_cmd else "cmd"
        self.debug_text = "[%s: %s]\n[dir: %s]\n[path: %s]" % (kind, command, working_dir or os.getcwd(), path)
        try:
            if working_dir:
                os.chdir(working_dir)
            self.proc = AsyncProcess(cmd, shell_cmd, all_env, self, **options)
        except OSError as e:
            return self.write("%s\n%s\n[Finished]" % (e, self.debug_text))
        self.proc.start()

    def is_enabled(self, kill=False, **_):
        return not kill or (self.proc is not None and self.proc.poll())

    def write(self, characters):
        if self.output_view:
            self.output_view.run_command(
                "append", {"characters": characters, "force": True, "scroll_to_end": True}
            )

    def on_data(self, proc, data):
        self.append_string(proc, data)

    def on_finished(self, proc):
        self.finish(proc)

    # The names of older versions.

    def append_string(self, proc, text):
        if proc == self.proc:
            self.write(text)

    def finish(self, proc):
        if proc != self.proc or self.quiet:
            return
        code, seconds = proc.exit_code(), time.time() - proc.start_time
        took = "%.1fs" % seconds if seconds >= 1 else "%.0fms" % (seconds * 1000)
        if code:
            self.write("[Finished in %s with exit code %d]\n%s" % (took, code, self.debug_text))
        else:
            self.write("[Finished in %s]" % took)

    def update_annotations(self):
        pass

    def hide_annotations(self):
        pass

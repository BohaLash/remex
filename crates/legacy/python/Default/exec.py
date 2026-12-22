import codecs
import os
import signal
import subprocess
import sys
import threading
import time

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
        decoder = codecs.getincrementaldecoder("utf-8")("replace")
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
    """Runs a build. The editor does that itself."""

    def run(self, **args):
        self.window.run_command("exec", args)

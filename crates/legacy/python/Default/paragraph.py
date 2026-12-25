import re

import sublime
import sublime_plugin


def is_paragraph_separating_line(view, line):
    return not view.substr(line).strip()


def expand_to_paragraph(view, pt):
    """The lines around a position up to an empty one."""
    line = view.full_line(pt)
    if is_paragraph_separating_line(view, line):
        return sublime.Region(pt, pt)
    begin, end = line.begin(), line.end()
    while begin > 0:
        above = view.full_line(begin - 1)
        if is_paragraph_separating_line(view, above):
            break
        begin = above.begin()
    while end < view.size():
        below = view.full_line(end)
        if is_paragraph_separating_line(view, below):
            break
        end = below.end()
    return sublime.Region(begin, end)


def all_paragraphs_intersecting_selection(view, region):
    found, pt = [], region.begin()
    while True:
        paragraph = expand_to_paragraph(view, pt)
        if not paragraph.empty():
            found.append(paragraph)
        pt = max(paragraph.end(), view.full_line(pt).end())
        if pt >= region.end() or pt >= view.size():
            return found


class WrapLinesCommand(sublime_plugin.TextCommand):
    """The editor does that itself."""

    def run(self, edit, **args):
        self.view.run_command("wrap_lines", args)


class OldWrapLinesCommand(WrapLinesCommand):
    """Packages with a wrapping of their own use this."""

    def width_in_spaces(self, text, tab_width):
        return len(text.expandtabs(tab_width))

    def extract_prefix(self, region):
        """The indentation and the mark of a comment that all lines begin with."""
        lines = self.view.substr(region).rstrip("\n").split("\n")
        for pattern in (r"[ \t]*(//+|/?\*+|#+|;+|%+|--+|>+|\")[ \t]*", r"[ \t]*"):
            found = re.match(pattern, lines[0])
            if found and found[0] and all(line.startswith(found[0]) for line in lines):
                return found[0]
        return None

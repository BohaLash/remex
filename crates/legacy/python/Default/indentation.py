import sublime


def get_tab_size(view):
    return int(view.settings().get("tab_size", 4)) or 1


def line_and_normed_pt(view, pt):
    """The row and the column on the screen, where tabs are wide."""
    row, col = view.rowcol(pt)
    size, normed = get_tab_size(view), 0
    for c in view.substr(sublime.Region(pt - col, pt)):
        normed += size - normed % size if c == "\t" else 1
    return row, normed


normed_rowcol = line_and_normed_pt


def is_ws(text):
    return not text.strip(" \t")


def line_start(view, pt):
    return view.line(pt).begin()


def normed_indentation_pt(view, sel, non_space=False):
    """Where the text of a line starts on the screen. Spaces after the start of
    the region count only up to there, unless `non_space` is set."""
    pt, end = line_start(view, sel.begin()), sel.begin()
    if non_space:
        end = view.line(pt).end()
    while pt < end and is_ws(view.substr(sublime.Region(pt, pt + 1))):
        pt += 1
    return line_and_normed_pt(view, pt)[1]

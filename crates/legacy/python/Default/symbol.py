import sublime


def lookup_symbol(window, symbol):
    if len(symbol.strip()) < 3:
        return []
    found = window.lookup_symbol_in_open_files(symbol)
    known = {place[0] for place in found}
    return found + [p for p in window.lookup_symbol_in_index(symbol) if p[0] not in known]


def symbol_at_point(view, pt):
    """The symbol there with its places. Several words may make up one."""
    kinds = sublime.CLASS_WORD_START | sublime.CLASS_WORD_END
    for region in (view.expand_by_class(pt, kinds, "[]{}()<>:."), view.word(pt)):
        symbol = view.substr(region)
        locations = lookup_symbol(view.window(), symbol)
        if locations:
            break
    return symbol, locations


def navigate_to_symbol(view, symbol, locations):
    window = view.window()

    def go(i):
        if i >= 0:
            path, _, (row, column) = locations[i]
            window.open_file("%s:%d:%d" % (path, row, column), sublime.ENCODED_POSITION)

    if len(locations) == 1:
        go(0)
    elif locations:
        window.show_quick_panel(["%s:%d" % (name, at[0]) for _, name, at in locations], go)

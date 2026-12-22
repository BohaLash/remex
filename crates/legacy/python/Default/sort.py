import random


def permute_selection(f, view, edit):
    """Puts the texts of the selections in another order."""
    regions = [r for r in view.sel() if not r.empty()]
    texts = f([view.substr(r) for r in regions])
    for region, text in reversed(list(zip(regions, texts))):
        view.replace(edit, region, text)


def permute_lines(f, view, edit):
    for region in reversed([r for r in view.sel() if not r.empty()]):
        lines = view.line(region)
        view.replace(edit, lines, "\n".join(f(view.substr(lines).split("\n"))))


def shuffle(items):
    random.shuffle(items)
    return items

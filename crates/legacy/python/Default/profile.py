import sublime_plugin


def profile_text():
    """The editor does not count how long each plugin takes."""
    return "Remex has no profile of its plugins.\n\nPlugins that are loaded:\n" + "".join(
        f"    {name}\n" for name in sorted(sublime_plugin.modules)
    )

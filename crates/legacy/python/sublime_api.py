"""The functions below the classes of the API that some plugins call."""

import sublime


def html_sheet_set_contents(sheet, contents):
    sublime.HtmlSheet(sheet).set_contents(contents)


def window_new_html_sheet(window, name, contents, flags, group):
    return sublime.Window(window).new_html_sheet(name, contents, flags, group).id()


def log_message(text):
    sublime.log_message(text)


def message_dialog(text):
    sublime.message_dialog(text)


def set_timeout(callback, delay=0):
    sublime.set_timeout(callback, delay)


def set_timeout_async(callback, delay=0):
    sublime.set_timeout_async(callback, delay)


def settings_get(settings, key):
    return sublime.Settings(settings).get(key)


def view_size(view):
    return sublime.View(view).size()

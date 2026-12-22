"""Plugins ask here why they are loaded. Nothing installs them behind the back
of the editor, so there is never an event."""


def install(name):
    return False


def pre_upgrade(name):
    return False


def post_upgrade(name):
    return False


def remove(name):
    return False

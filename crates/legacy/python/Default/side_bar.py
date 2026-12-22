"""Commands of the side bar that plugins build upon. The editor does the work."""

import sublime_plugin


class _SideBarCommand(sublime_plugin.WindowCommand):
    def run(self, **args):
        self.window.run_command(self.name(), args)


class NewFileAtCommand(_SideBarCommand):
    pass


class NewFolderCommand(_SideBarCommand):
    pass


class RenamePathCommand(_SideBarCommand):
    pass


class OpenContainingFolderCommand(_SideBarCommand):
    pass


class OpenFolderCommand(_SideBarCommand):
    pass


class FindInFolderCommand(_SideBarCommand):
    pass

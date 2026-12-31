# Remex on Linux

Remex talks to Wayland and X11 by itself, without GTK, Qt or a web view, and draws
with the processor. That keeps it as small as on the Mac, and lets it start in a few
hundredths of a second, also in a virtual machine or over the network.

## What it uses

Only a C library, `fontconfig`, `freetype` and `xkbcommon` have to be there. The
rest is loaded when it is needed, and Remex goes on without it:

| | For |
|---|---|
| `harfbuzz` | Ligatures, and scripts whose letters join, such as Arabic and Devanagari |
| `cairo` | Emoji in color, in the newer kinds of fonts for them |
| `gdk-pixbuf` | Pictures: in tabs, and in Markdown previews |
| `hunspell` and a dictionary, such as `hunspell-en-us` | `"spell_check": true` |
| `xkbcommon-x11` | Dead keys, Compose and other layouts than the first, with X11 |
| A desktop portal | File dialogs, and dark mode as in the desktop |
| `kdialog` or `zenity` | File dialogs where there is no portal |
| `curl` | Installs packages |

Without a portal and those programs, Remex asks for a path in a line of its own.

## The window

Tabs are in the title bar, and the menus are behind the button ☰, or F10. Drag the
empty part of the bar to move the window, and double-click it to fill the screen. A
right click there shows the menu for windows. Tabs can be dragged into another
window, or out into a new one.

`"system_title_bar": true` in the settings gives the window the title bar of the
desktop instead, from the next window on. Window managers that tile windows, such as i3 and Sway, get
windows without shadows and round corners.

A middle click pastes what is selected in any program. The text is in the font that
the desktop uses for `monospace`; the setting `font_face` takes the name of any
other.

## Keys

They are those of Sublime Text for Linux. Input methods work through IBus and
Fcitx, with X11 as well as Wayland.

## Where things are

| | |
|---|---|
| Settings and packages | `~/.config/remex`, or `$XDG_CONFIG_HOME/remex` |
| The same, elsewhere | `remex --home FOLDER`, or `$REMEX_HOME` |
| Deleted files | The trash of the desktop |

## If something is wrong

- `REMEX_DISPLAY=x11` or `REMEX_DISPLAY=wayland` makes Remex use that one. By default
  it takes Wayland where there is some.
- `remex --foreground` stays in the terminal and shows its messages there.
- `REMEX_TIME=1 remex --foreground` tells how long the first window took.

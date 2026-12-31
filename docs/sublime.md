# Sublime Text packages

## What works as it is

These files are read by Remex itself, without Python and at full speed. They go
to the same places as in Sublime Text: `Packages/<Name>`, `Packages/User` for
your own, and `Installed Packages/<Name>.sublime-package`.

| Files | |
|---|---|
| `.sublime-syntax`, `.tmLanguage` | Syntaxes, also with `extends`, `embed` and `branch` |
| `.sublime-color-scheme`, `.tmTheme` | Color schemes |
| `.sublime-theme` | Themes, with their images |
| `.sublime-settings` | Settings, also by platform and syntax, with `extensions` for files that a syntax is for |
| `.sublime-keymap`, `.sublime-mousemap` | Keys and mouse buttons, with their contexts |
| `.sublime-commands`, `.sublime-menu` | The command palette and menus |
| `.sublime-snippet`, `.tmSnippet`, `.sublime-completions` | Snippets and completions |
| `.sublime-build`, `.sublime-macro` | Build systems and macros |
| `.tmPreferences` | Comments, indentation and symbols |
| `.sublime-project` | Projects |

On the Mac, shortcuts that you give to menu items in System Settings → Keyboard →
Keyboard Shortcuts → App Shortcuts come before every key map. So do the keys with
which the system arranges windows, such as globe+ctrl+F. Shortcuts that work in
all applications never reach Remex.

The menu *Remex → Services* has what other applications can do with the selected
text. A shortcut that you gave to one of them, in System Settings or in the
Shortcuts app, comes before every key map. If the service has nothing to do, as
without a selection, the key map gets the key. A shortcut that came with a
service works where no key map uses the same keys.

**Preferences › Import from Sublime Text…** copies your packages and settings.
It changes nothing in Sublime Text and overwrites nothing in Remex.

## Legacy plugins

Plugins in Python are called *legacy* in Remex. They need Python 3.14, which is
**not part of the app**. **Preferences › Legacy Plugins › Install Support…**
downloads it (24 MB, 66 MB on the disk; for Linux 33 MB and 101 MB) from
[python-build-standalone](https://github.com/astral-sh/python-build-standalone)
and checks that it is the expected file. *Remove Support* deletes it again.

**Plugins for Python 2** and for early versions of Python 3 are translated when
they do not load otherwise. The tool for that,
[fissix](https://pypi.org/project/fissix/), comes with the download and takes
another 0.2 MB. The files of the package stay as they are: the translation is
kept beside the support, until the package or Remex changes.

A translated plugin also runs as it did in Python 2: text and bytes can be
mixed, whole numbers divided by whole numbers are whole numbers, and it finds
its other files as in Sublime Text 2, by their bare names and from its own
folder. Files that contain only compiled code of Python 2 (`.pyc`) cannot be
translated.

> **Legacy plugins cost speed.** They run in a process of their own that uses
> more memory. The window does not wait for them at launch, but they are ready
> later than the rest. Whenever a plugin has to answer before the editor can go
> on, as for a key with a condition of its own, you wait for it, but never for
> long: one second while you type, two for a command, and three before a file is
> saved. After that the editor goes on, and waits for nothing else until the
> plugin is done. If you change the text meanwhile, a slow command cannot
> overwrite that. Without the support, or without such plugins, nothing of this
> is there.

If the process crashes, it starts again by itself. After three crashes within a
minute it stays off until **Legacy Plugins › Restart**. The console tells which
command was the last one.

Plugins and builds find the same programs as your terminal, also if Remex was
started from the Dock: on the Mac it asks your login shell for its variables,
such as `PATH`. The setting `shell_environment` turns that off.

The setting `legacy_python` can name another Python, such as
`"/opt/homebrew/bin/python3.12"`. A few plugins were made for Python 3.8 only and
need that one.

For something new, or to replace a slow plugin, write it
[in Lua](plugins.md).

To install plugins in Python, copy packages by hand, or put `Package Control.sublime-package` into
`Installed Packages`: Package Control runs as a legacy plugin.

### What differs

The answers of the plugin API were compared with those of Sublime Text Build
4215, with one plugin that asks both about 5000 questions. Nearly all are equal;
most others are about places outside of the text. What is known to be
missing or different:

- `minihtml` works in popups, phantoms and tabs, with all the tags and properties
  that Sublime Text lists. Where Sublime Text has quirks, such as lines that
  overlap below an `inline-block`, Remex does what CSS says. If the corners of a
  box have different radii, the largest counts for all of the round ones.
- Images do not open in a tab yet, so there are no image sheets.
- `workspace_file_name` always gives `None`.
- All plugins run in Python 3.14, also those for 3.3 and 3.8. Sublime Text Build
  4215 does the same unless you turn its Python 3.3 on. Much of what later
  versions of Python have removed is added again, as far as packages needed it.
- Spelling is checked by the system. On the Mac that is not with the dictionaries
  of Hunspell, and an empty `dictionary` finds the language out for each sentence.
  On Linux it is with those of Hunspell that are installed, and an empty
  `dictionary` is the language of the system. A setting that names a file, such as
  `en_US.dic`, counts as that language.
- The package Vintage is not part of Remex, and packages that build on it do not
  load. Use NeoVintageous for the keys of Vim: of its own 2,451 tests, 2,421 pass
  in Remex and 2,400 in Sublime Text, and none that passes there fails here.
- Plugins with programs of their own for Windows only do not work elsewhere.

## All packages

In December 2026 a program tested every package that Package Control has for
macOS and Sublime Text Build 4215, 4,796 of them, on a Mac with an M1. Each was
installed into an empty home folder, with the libraries and packages that it
asks for, in a sandbox without a network. The test read all of its files,
started its plugins, typed, saved and asked for completions in files of several
languages, and ran up to 60 of its commands from the command palette, 9,122 in
all.

| Packages | | |
|---|--:|--:|
| with plugins | 2,902 | |
| … all plugins load | 2,837 | 97.8% |
| … some of them load | 27 | 0.9% |
| … none loads | 38 | 1.3% |
| without plugins | 1,865 | |
| … all files are read | 1,838 | 98.6% |
| … a file has a mistake | 27 | 1.4% |
| could not be downloaded | 29 | |

The editor never crashed. One package, CompareHistory, was not done within a
minute, but needed four seconds when it was tried again, twice. *Loads* does not
say that every feature works: many commands need a program, an account or a
network.

Without the translation from Python 2 there were 96 packages that do not load
completely; it makes 31 of them work. When Sublime Text Build 4215 got 95 of the
96, it loaded none further than Remex does now. What is left has mistakes that
no translation can mend, contains tests or tools that are no plugins, brings
programs for other processors, or misses a library, a program or a network.

After the last change to the translation the 463 packages that it could touch,
that had failed before or that were picked at random were tested again; the other
results are from before.

### Packages for Sublime Text 2

An older list of Package Control names packages that were made for Sublime Text 2
only. Current versions of Package Control do not offer them, so they are not part
of the numbers above. 364 with plugins can still be downloaded, and were tested
in the same way as unpacked folders:

| Packages | | |
|---|--:|--:|
| all plugins load | 336 | 92.3% |
| some of them load | 14 | 3.8% |
| none loads | 14 | 3.8% |

Without a translation 190 of them load completely. Most of the rest ask for a
library, a program or another package that is not there, contain programs for
other processors, are for Windows only, or have mistakes of their own. Another 92
packages of that list cannot be downloaded any more.

## Commands compared with Sublime Text

In December 2026 the commands of all these packages were run in Remex and in
Sublime Text Build 4215: each once, in the same small file with the same text
selected, without a network and with nobody to answer questions. Then the text,
the tabs, the dialogs and the errors were compared. 8,150 commands of about
1,600 packages exist in both editors. Those that differed were run again, each in
an editor of its own:

| Result | Commands | |
| --- | ---: | ---: |
| the same result | 6,849 | 84.0% |
| the same kind of error in both | 868 | 10.7% |
| an error, or a crash, only in Sublime Text | 201 | 2.5% |
| other text by nature: random, the time, the clipboard | 80 | 1.0% |
| both stop answering | 6 | 0.1% |
| something else differs | 146 | 1.8% |

So **94.7% do the same**. Many of them need a program, a server or an answer that
was not there, or do nothing in that file: this shows that they start and end
alike, not that every feature works.

The 146 include 63 errors that only Remex shows:

- 40 are of SublimeREPL, which in Remex tries to start interpreters that were not
  installed, while Sublime Text stays silent.
- 8 are of Spotify, whose AppleScript the test did not let through.
- 5 are of WebOS, whose tools were not set up. Its other commands tell in Remex
  what they miss. In Sublime Text none of them does anything.
- 4 are of TypeTodo, which waits to be told that a window became active. Sublime
  Text does not say so in the background, where it was tested.
- 3 are of Schemr, which looks for color schemes that come with Sublime Text.
- 3 are of three other packages.

In 38 cases both show an error, but not the same.

Another 741 commands exist only in Remex. 673 of them are of 86 packages none of
whose commands were there in Sublime Text.

## Tests that packages bring along

181 packages have tests that run inside the editor. They ran in both, each package
in an editor of its own, with the linters and language servers that they need:

| | Remex | Sublime Text 4215 |
| --- | ---: | ---: |
| tests that ran | 4,530 | 3,506 |
| passed | 3,563 | 2,963 |

77 tests passed only in Sublime Text. 71 of them are of SublimeLinter, and are
disturbed by the news that a view became active, which Sublime Text does not send
in the background. Four are of Test Plier, which puts its own objects in place of
the editor, one of FlowType, and one of EasyClangComplete that passes at times.
The packages Nodejs, JavaScript Enhancements and Zukan Icon Theme do not get to
the end of their tests in either editor.

## Language servers

[LSP](https://github.com/sublimelsp/LSP) is not in the list below, which counts
all installations ever. Version 2.16 and 22 packages for it were tried in Remex and
in Sublime Text 4215 with the same steps, in a sandbox where they could download
their servers. They installed them as they do for everyone: through `npm`, `uv` or
from GitHub. Each opened a file with mistakes, and the errors, completions, hover,
definition, rename, symbols, code actions and formatting were compared.

| Result | Packages |
| --- | --- |
| same answers in both editors | LSP-basedpyright, -bash, -css, -dockerfile, -eslint, -html, -intelephense, -json, -lua, -marksman, -pyright, -ruff, -rust-analyzer, -stylelint, -svelte, -tailwindcss, -taplo, -TexLab, -typescript, -vue, -yaml |
| the same up to signing in, which needs an account | LSP-copilot |

With `clangd`, which LSP starts without another package, a C file works too, also
when it is open in two views. With LSP-pyright and LSP-typescript, more was done as in
daily work: accepting completions, typing on, undoing, looking at the parameters of
a call, references and the call hierarchy. A server may support more than these steps.
LSP-vue needs LSP-typescript, and like LSP-dockerfile and LSP-svelte a package with
the syntax.

## The 100 most popular packages

The list follows the ranking of Package Control, from copies of its pages in the
Internet Archive of June to August 2026. The tests ran in December 2026 on
macOS, each package in an empty home folder.

- **used**: tried on real files with its main commands, and the result was
  looked at
- **works**: all of its files are read without an error; there is no code in it
- **loads**: all of its files are read, all of its plugins start, and those
  commands that are enabled without further setup were run. The editor never
  stopped. A command may still need a program, an account or a network that
  the tests did not have, so this does not say that every feature works.

All plugins of the 72 packages with plugins load, and 65 of them were used. For 36
of these the same steps were done in Sublime Text Build 4215, with the programs
that they need, such as Node, PHP, Git and an FTP server, and the texts, panels,
lists, popups and marks were compared.

| | Package | Made of | Result | |
|--:|---|---|---|---|
| 1 | Package Control | Python | used |  |
| 2 | Emmet | Python | used |  |
| 3 | SideBarEnhancements | Python | used |  |
| 4 | BracketHighlighter | Python | used |  |
| 5 | SublimeLinter | Python | used |  |
| 6 | WakaTime | Python | loads | Downloads its own program |
| 7 | SublimeCodeIntel | Python | loads | Needs the program `codeintel` |
| 8 | Sass | Python | used |  |
| 9 | HTML5 | Python | used |  |
| 10 | AutoFileName | Python | used | Before a folder is typed it lists the root, as in Sublime Text |
| 11 | ChineseLocalizations | Python | used |  |
| 12 | Alignment | Python | used |  |
| 13 | ColorPicker | Python | loads | Its window stops the editor for up to 2 seconds |
| 14 | Material Theme | Python | used |  |
| 15 | HTML-CSS-JS Prettify | Python | used |  |
| 16 | Pretty JSON | Python | used |  |
| 17 | A File Icon | Python | used |  |
| 18 | SFTP | Python | used | Version 3; version 2 is compiled for Python 3.8 only |
| 19 | Color Highlighter | Python | used | Reads only color schemes in the older format, `.tmTheme` |
| 20 | Git | Python | used |  |
| 21 | DocBlockr | Python | used |  |
| 22 | jQuery | configuration | works |  |
| 23 | 1337 Color Scheme | configuration | works |  |
| 24 | All Autocomplete | Python | used |  |
| 25 | Emmet Css Snippets | configuration | works |  |
| 26 | Anaconda | Python | used |  |
| 27 | Terminal | Python | used |  |
| 28 | MarkdownPreview | Python | used | Version 3, as version 2 is for older Pythons |
| 29 | Theme - Soda | configuration | works |  |
| 30 | GitGutter | Python | used |  |
| 31 | JsFormat | Python | used |  |
| 32 | Babel | Python | used |  |
| 33 | HTMLBeautify | Python | used |  |
| 34 | LiveReload | Python | used |  |
| 35 | AdvancedNewFile | Python | used |  |
| 36 | Less | Python | used |  |
| 37 | MarkdownEditing | Python | used |  |
| 38 | JavaScript Completions | Python | used | Some commands fail on their own data |
| 39 | 10% Too Dull for My Tastes Color Scheme | configuration | works |  |
| 40 | Python 3 | configuration | works |  |
| 41 | TypeScript | Python | used |  |
| 42 | ayu | Python | used |  |
| 43 | Vue | configuration | works |  |
| 44 | Indent XML | Python | used |  |
| 45 | Theme - Spacegray | configuration | works |  |
| 46 | CSS3 | Python | used |  |
| 47 | View In Browser | Python | used |  |
| 48 | Autoprefixer | Python | used |  |
| 49 | 3024 Color Scheme | configuration | works |  |
| 50 | Terminus | Python | used |  |
| 51 | AngularJS | Python | used |  |
| 52 | Phpcs | Python | used | Needs PHP and `phpcs.phar` |
| 53 | Bootstrap 3 Snippets | configuration | works |  |
| 54 | Seti_UI | configuration | works |  |
| 55 | Colorsublime | Python | loads | Needs its web service |
| 56 | Predawn | configuration | works |  |
| 57 | Nodejs | Python | used |  |
| 58 | LaTeXTools | Python | used |  |
| 59 | Compare Side-By-Side | Python | used |  |
| 60 | PackageResourceViewer | Python | used |  |
| 61 | CSScomb | Python | used |  |
| 62 | Markdown Extended | configuration | works |  |
| 63 | FileDiffs | Python | used |  |
| 64 | CodeFormatter | Python | used |  |
| 65 | HTMLAttributes | configuration | works |  |
| 66 | Theme - Afterglow | configuration | works |  |
| 67 | Color Highlight | Python | used |  |
| 68 | FileIcons | configuration | works |  |
| 69 | CoffeeScript | Python | used |  |
| 70 | BlackBird-ColorScheme | configuration | works |  |
| 71 | CTags | Python | used | Needs Universal Ctags |
| 72 | Boxy Theme |  | not tested | Its repository is gone |
| 73 | Agila Theme | Python | used |  |
| 74 | Emmet Style Reflector | Python | used |  |
| 75 | Theme - Flatland | configuration | works |  |
| 76 | Bootstrap 4 Autocomplete | Python | used |  |
| 77 | 1Self | Python | loads | Needs its web service |
| 78 | Javascript Beautify | Python | used |  |
| 79 | Jade | configuration | works |  |
| 80 | IMESupport | Python | loads | Only useful on Windows |
| 81 | JSHint | Python | used |  |
| 82 | Materialize | Python | used |  |
| 83 | JavaScript & NodeJS Snippets | configuration | works |  |
| 84 | Dracula Color Scheme | configuration | works |  |
| 85 | JavaScriptNext - ES6 Syntax | configuration | works |  |
| 86 | CSS Snippets | configuration | works |  |
| 87 | Tag | Python | used |  |
| 88 | sublimelint | Python | loads | Asks a web service |
| 89 | ReactJS | configuration | works |  |
| 90 | MarkdownLivePreview | Python | used |  |
| 91 | Bootstrap 3 Autocomplete | Python | used |  |
| 92 | PHP Companion | Python | used |  |
| 93 | jQuery Snippets pack | configuration | works |  |
| 94 | LocalizedMenu | Python | used |  |
| 95 | SyncedSideBar | Python | used |  |
| 96 | JSX | configuration | works |  |
| 97 | SublimeLinter-csslint | Python | used |  |
| 98 | HTML Snippets | configuration | works |  |
| 99 | JSON Reindent | Python | used |  |
| 100 | Jedi - Python autocompletion | Python | used | Needs `python_interpreter` set to a Python before 3.12, such as `/usr/bin/python3` |

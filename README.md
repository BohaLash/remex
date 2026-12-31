# Remex

A small, fast, open-source text editor written in Rust. The app is under 5 MB\*,
opens in less than a tenth of a second, and stays light even with files of many
gigabytes.

Core ideas:

- a simple and familiar interface
- extremely fast, and light on memory and disk
- edits huge files right on the disk, without loading them into memory
- backward compatible with Sublime Text plugins

![Remex with its own source: the side bar, tabs in the title bar and the minimap](assets/screenshot.png)

> Status: early. There are apps for macOS 11 and later, tested on macOS 26 with
> Apple silicon, and for Linux with Wayland or X11. One for Windows is planned,
> see the [roadmap](ROADMAP.md).

## Download

### macOS

For [Apple silicon](https://github.com/BohaLash/remex/releases/latest/download/Remex-apple.zip),
for [Intel](https://github.com/BohaLash/remex/releases/latest/download/Remex-intel.zip),
or for [both](https://github.com/BohaLash/remex/releases/latest/download/Remex-universal.zip).
Unpack it and move `Remex.app` to the folder Applications.

The app has no certificate of Apple yet, so macOS refuses to open it the first
time. To allow it, choose **Open Anyway** in **System Settings › Privacy &
Security**. Up to macOS 14, a right click on the app and **Open** does the same.

### Linux

![Remex on Linux, with its menu open](assets/linux.png)

| | Debian, Ubuntu, Mint… | Any other |
|---|---|---|
| Intel and AMD | [.deb](https://github.com/BohaLash/remex/releases/latest/download/Remex-linux-x86_64.deb) | [.tar.gz](https://github.com/BohaLash/remex/releases/latest/download/Remex-linux-x86_64.tar.gz) |
| ARM | [.deb](https://github.com/BohaLash/remex/releases/latest/download/Remex-linux-aarch64.deb) | [.tar.gz](https://github.com/BohaLash/remex/releases/latest/download/Remex-linux-aarch64.tar.gz) |

Install the first with `sudo apt install ./Remex-linux-*.deb`. The other works from
where you unpack it; its `install.sh` adds Remex to the applications of your account,
and `install.sh --remove` takes it away again.

It needs glibc 2.35, as in Ubuntu 22.04, Debian 12 and Fedora 36, and
`fontconfig`, `freetype` and `xkbcommon`, which every desktop has. What else it
finds, it uses: `harfbuzz` for ligatures and scripts such as Devanagari, `cairo` for
emoji in color, `hunspell` for spelling, `gdk-pixbuf` for pictures, and the
desktop's portal for file dialogs and dark mode. More is in
[Remex on Linux](docs/linux.md).

## Features

- **Familiar.** Tabs, a side bar, a minimap, a command palette, Goto Anything and
  many carets at once, with the shortcuts you expect.
- **Uses packages for Sublime Text.** Syntaxes, color schemes, themes, key maps,
  snippets, completions, menus, macros, build systems and settings work as they
  are, at full speed. *Import from Sublime Text* copies what you have.
- **Runs Python plugins too**, if you want: they are an optional download. Of
  2,902 packages with plugins that Package Control offers for the Mac, 97.8% load
  completely, and 94.7% of the commands compared do the same as in Sublime Text.
  Old ones are translated from Python 2 on the way: of 364 packages for Sublime
  Text 2 only, 92% load completely. See
  [Sublime Text packages](docs/sublime.md).
- **Works with language servers** through the package
  [LSP](https://github.com/sublimelsp/LSP), for completions, errors, definitions,
  renaming and more. 22 packages for servers were tried, see
  [Language servers](docs/sublime.md#language-servers).
- **New plugins are written in Lua**, see [Plugins in Lua](docs/plugins.md).
- **Has its own packages**, which are optional: [language servers](docs/lsp.md),
  [Git](docs/git.md), [Markdown preview](docs/markdown.md), [CSV](docs/csv.md),
  [JSON](docs/json.md) and [rustfmt](docs/rustfmt.md).
- **Installs packages** from a list, from a link to a Git repository, or from a
  folder or zip file, see [Packages](docs/packages.md).
- **Edits files of many gigabytes.** They stay on the disk, and only what you
  see and change is in memory.

## Numbers

### macOS

| | Remex | Sublime Text | Zed | Lapce | VS Code |
|---|--:|--:|--:|--:|--:|
| Version | | 4215 | 1.33.0 | 0.4.6 | 1.151.1 |
| Size of the app | **4.7 MB** | 146 MB | 201 MB | 95 MB | 1,533 MB |

From the launch until the window is there:

| | Remex | Sublime Text | Zed | Lapce | VS Code |
|---|--:|--:|--:|--:|--:|
| A source file | **62 ms** | 282 ms | 279 ms | 226 ms | 367 ms |
| A log of 200 MB | **72 ms** | 286 ms | 721 ms | 286 ms | 369 ms |
| A log of 1 GB | **90 ms** | 274 ms | 1.9 s | 375 ms | asks first |

From the launch until its text can be read (this way of measuring slows every
launch down, so compare these only with each other):

| | Remex | Sublime Text | Zed | Lapce | VS Code |
|---|--:|--:|--:|--:|--:|
| A source file | **0.15 s** | 0.51 s | 0.50 s | 0.78 s | 0.97 s |
| A log of 200 MB | **0.15 s** | 4.1 s | 0.73 s | 1.5 s | 2.1 s |
| A log of 1 GB | **0.17 s** | 18.6 s | 2.0 s | 9.8 s | asks first |

| Memory | Remex | Sublime Text | Zed | Lapce | VS Code |
|---|--:|--:|--:|--:|--:|
| An empty window | **39 MB** | 134 MB | 112 MB | 76 MB | 795 MB |
| A source file with 800 lines | **43 MB** | 139 MB | 126 MB | 84 MB | 1,080 MB |
| 50 tabs | **46 MB** | 156 MB | 175 MB | 275 MB | 980 MB |
| A Rust file with 60,000 lines | **48 MB** | 150 MB | 252 MB | 98 MB | 1,070 MB |
| A log of 200 MB | **43 MB** | 496 MB | 700 MB | 1,353 MB | 1,180 MB |
| A log of 1 GB | **45 MB** | 1,482 MB | 3,118 MB | 5,497 MB | asks first |
| A minimized window with 100 lines | **28 MB** | 140 MB | 123 MB | 79 MB | 883 MB |

From a key to the first change on the screen, in milliseconds:

| | Remex | Sublime Text | Zed | Lapce | VS Code |
|---|--:|--:|--:|--:|--:|
| Type a letter | **15–18** | 41 | 36–41 | 33–39 | 39–41 |
| Move the caret down | **14–16** | 26–31 | 26–31 | 30–35 | 38–39 |
| Command palette | **14–16** | 36–37 | 37–38 | 36–39 | 52–55 |
| Goto Anything, or the file finder | **19–20** | 26–28 | 42–43 | 30–34 | 40–42 |
| New tab | **17** | 35–42 | 42–43 | 39–42 | 54–57 |
| Page Down, after a pause | **23–30** | 33–40 | 35–37 | 40–43 | 40–41 |
| Find, after a pause | 27–36 | 37–40 | 27–33 | 36–40 | 43–47 |
| Next tab, after a pause | 30–36 | 59 | 31–33 | 37–39 | 59–68 |

Most of that time is spent by macOS and the display. Remex itself, with the
graphics chip, typically needs less than 7 ms for an everyday action: a letter, a
new line, undo, moving the caret, a page down, the palette or another tab. It
takes longer for:

- Commenting a line: 9 to 12 ms.
- A file of 1 GB: mostly 9 to 16 ms, about 20 ms to duplicate a line and 42 ms to
  jump to the end.
- Edits of a whole file at once: up to 19 ms with 800 lines. With 60,000 lines
  indenting, commenting, or typing at a caret in each of them takes 0.2 to 0.3 s.

Plugins in Python can add to this.

Measured on December 26, 2026, on a MacBook Air with an M1, 8 GB of memory and a
display with 60 Hz, macOS 26, with other programs running. Each editor had an
empty folder for its settings and no extensions; blinking carets and completions
while typing were off for the times of keys. Zed ran without language servers,
Zed and VS Code without AI. How to read this:

- *Size*: Remex and Zed are for Macs with Apple silicon only here. Sublime Text,
  Lapce and VS Code also contain the code for Intel; without it, Lapce would have
  about 45 MB. That of Remex is without the optional Python for old plugins.
- *Lapce* shows a terminal and a side bar at first, in a smaller window, and was
  left like that. It could not download its grammars, so its text had no colors,
  which saves it some work.
- *VS Code* does not open a file of 1 GB before you confirm it. In one of 200 MB
  it turns colors and some other features off.
- *Launch* times are medians: of 9 launches until the window is there and 5 until
  the text is, or 3 to 7 and 1 to 5 with the logs, with files already in the
  cache of the system. The text counts as readable once 90% of what the window
  shows in the end is there. On other days Remex took 68 to 87 ms with a source
  file. The first launch of a new build takes about 200 ms. Low Power Mode and
  the first launch after a restart of the computer were not measured.
- *Memory* is what the Activity Monitor shows, with all child processes, about
  eight seconds after the launch, or once the log of 1 GB was loaded, in windows
  of the size that each editor chooses. That of VS Code varies by 200 MB. The
  numbers depend on the state of the system: earlier in December Remex took 29 to
  35 MB in the same rows, and 16 MB when minimized.
- While you type, Remex takes about 20 MB more, and while you scroll about 35 MB,
  with short peaks of 50 MB: macOS keeps two or more pictures of a window then,
  each of 13 MB in a window of this size. A minimized window does not count its
  picture, which macOS may take when it needs the memory. Support for Python
  plugins adds 16 MB, once there is such a plugin.
- *Times of keys* are medians of 7 to 9 presses, and the range is that of two or
  three rounds. Differences of a few milliseconds mean nothing. "After a pause"
  means two seconds without a key, as otherwise the fading scroll bars of VS Code
  could not be told from an answer. Such a pause slows Remex down more than the
  others: without it, Find and Next tab take it 16 to 18 ms. The rounds of Remex
  ran up to half an hour after most others, as its first ones had other settings.
- The minimap shows a new letter together with the text in Remex, a few
  milliseconds later in Sublime Text and about 15 ms later in VS Code. Zed has it
  off by default, and Lapce has none.
- Smooth scrolling after Page Down ends after about 160 ms in Remex, 170 to 300 ms
  in Sublime Text, 160 ms in VS Code and 55 ms in Zed. In Remex and Sublime Text
  `"animation_enabled": false` turns it off.

Measured earlier, without Lapce and VS Code:

- With ↓ or Page Down pressed 60 times per second, Remex and Zed both show 60
  frames per second.
- To start and open a Rust file with 60,000 lines, with all of its colors, takes
  0.44 s of processor time in Remex, 1.0 s in Sublime Text and 1.4 s in Zed. For
  one with 1,300 lines it is 0.21 s, 0.61 s and 0.86 s.

`cargo run --release -p remex-mac --example startup -- PROGRAM FILE` measures
launch time and memory of any editor.

### Linux

| | Window after | Memory | Memory, screen with scale 2 |
|---|--:|--:|--:|
| An empty window | | 10 MB | 14 MB |
| A source file with 800 lines | 22 ms | 16 MB | 28 MB |
| A Rust file with 57,000 lines | | 24 MB | 37 MB |
| A log of 200 MB | 30 ms | | |
| A log of 1 GB | 33 ms | 17 MB | 29 MB |

A letter takes about 2 ms of processor time and a step of the wheel 1.4 ms, with all
of the drawing.

Measured on December 31, 2026, on a virtual server with a Xeon at 2.1 GHz, 4 cores and
no graphics chip, in a window of 1100 × 760 points under Sway. These are not to be
compared with those of the Mac above, as another computer and another way of
measuring were used. The times are medians of 15 starts, from the launch until the
first picture is given to the desktop, with files already in the cache of the system.
The memory is the proportional share (PSS), in which what the desktop uses as well,
such as the pictures, counts only in part; without such sharing it is 19 to 57 MB.

\* For any single processor architecture: 4.7 MB for Apple silicon and 4.8 MB for
Intel; 4.96 MB on Linux for x86_64 and 4.6 MB for ARM, as downloads 2.3 to 2.9 MB. A build for several architectures contains the program once for each, so
it can exceed that: the one for both kinds of Mac takes 8.6 MB, and 4.7 MB as a
download.

## Building

With a recent [Rust](https://rustup.rs) (1.100 was used) and a C compiler: the
command line tools of Xcode on the Mac, or `gcc` on Linux, where no other
packages for development are needed:

```sh
cargo run --release -p remex -- FILE   # try it
cargo test --workspace                 # on Linux with --exclude remex-mac

scripts/bundle.sh                      # makes target/Remex.app
scripts/release.sh                     # makes the downloads for the Mac in target/dist
scripts/linux.sh                       # makes the downloads for Linux in target/dist
```

`remex --help` lists the options of the command line. The settings are in
`~/Library/Application Support/Remex` on the Mac and in `~/.config/remex` on
Linux; `--home FOLDER` uses another place.

## The code

| Crate | |
|---|---|
| `text` | The rope: text in memory, or in pieces of a file on the disk |
| `regex` | Regular expressions as in Oniguruma, for syntaxes and searching |
| `config` | JSON with comments, settings, packages, property lists |
| `syntax` | `.sublime-syntax` and `.tmLanguage`, scopes and selectors |
| `theme` | Color schemes and themes |
| `editor` | Everything an editor does, without a screen |
| `ui` | Turns the editor into a list of shapes to draw |
| `mac` | Windows, menus, keys, fonts and drawing with Metal |
| `linux` | Windows, keys, fonts and dialogs with Wayland or X11, without a toolkit |
| `raster` | Draws the shapes with the processor, for Linux |
| `ctext` | Reads the text of old input methods of X11 |
| `lua` | Plugins in Lua |
| `legacy` | Plugins in Python, in a process of their own |
| `store` | Installs and updates packages |
| `remex` | The program |

## License

[MIT](LICENSE). The syntaxes in `packages/vendor` come from
[sublimehq/Packages](https://github.com/sublimehq/Packages) and have
[their own license](packages/vendor/LICENSE).
Those of all libraries come with the app: in `Contents/Resources/Licenses.txt`,
or in `share/doc/remex/copyright` on Linux.

Remex is not connected to Sublime HQ. Sublime Text is their trademark.

# Remex

A small, fast, open-source text editor written in Rust. If Zed is VS Code
reimagined, Remex is Sublime Text reimagined.

![Remex with its own source: the side bar, tabs in the title bar and the minimap](assets/screenshot.png)

> Status: early. It is made for macOS 11 and later, and was tested on macOS 26
> with Apple silicon. Everything below the user interface is meant to be
> portable, but there are no apps for Linux and Windows yet.

- **Familiar.** The look, the key bindings, the menus and the commands are those
  you know from Sublime Text.
- **Uses Sublime packages.** Syntaxes, color schemes, themes, key maps, snippets,
  completions, menus, macros, build systems and settings work as they are, at
  full speed. *Import from Sublime Text* copies what you have.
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
- **Edits files of many gigabytes.** They stay on the disk, and only what you
  see and change is in memory.

## Numbers

| | Remex | Sublime Text 4215 | Zed 1.33.0 |
|---|--:|--:|--:|
| Size of the app | **4.7 MB** | 146 MB | 201 MB |
| Launch with a source file | **86 ms** | 285 ms | 250 ms |
| Launch with a log of 200 MB | **95 ms** | 273 ms | 471 ms |
| Launch with a log of 1 GB | **97 ms** | 290 ms | not measured |

| Memory | Remex | Sublime Text | Zed |
|---|--:|--:|--:|
| An empty window | **29 MB** | 149 MB | 106 MB |
| A source file with 800 lines | **31 MB** | 174 MB | 119 MB |
| 50 tabs | **32 MB** | 185 MB | 168 MB |
| A Rust file with 60,000 lines | **35 MB** | 181 MB | 199 MB |
| A log of 200 MB | **31 MB** | 507 MB | 701 MB |
| A log of 1 GB | **31 MB** | not measured | not measured |
| A minimized window with 100 lines | **16 MB** | 154 MB | 115 MB |

From a key to the first change on the screen:

| | Remex | Sublime Text | Zed |
|---|--:|--:|--:|
| Type a letter | **23 to 28 ms** | 36 to 42 ms | 32 to 36 ms |
| … until the minimap shows it as well | **27 ms** | 50 ms | 61 to 74 ms |
| Move the caret down | **23 ms** | 29 ms | 35 ms |
| Page Down | **27 ms** | 32 ms | 32 ms |
| Command palette | **15 ms** | 40 ms | 34 ms |
| Goto Anything, or the file finder | **14 ms** | 29 ms | 47 ms |
| Find | 26 ms | 37 ms | 30 ms |
| New tab | **18 ms** | 40 ms | 50 ms |
| Next tab | **12 ms** | 49 ms | 40 ms |

Measured on a MacBook Air with an M1, 8 GB of memory and a display with 60 Hz,
macOS 26, December 2026, while Spotlight and the analysis of photos kept about
one and a half processor cores busy. Each editor had an empty folder for its
settings; Zed ran without language servers and AI. How to read this:

- *Size* is that of the app for one kind of processor, without the optional
  Python for old plugins.
- *Launch* is the median time from starting the process until its window is on
  the screen, with files already in the cache of the system. It does not tell
  when the text of a large file is complete, which Sublime Text loads after
  that. With five seconds of rest before each launch Remex took 69 to 87 ms, and
  70 to 83 ms on another day, on battery. The window has its text by then; the
  title bar of the system replaces a picture of it about 35 ms later. The first
  launch of a new build takes about 200 ms. Low Power Mode and the first launch
  after a restart of the computer were not measured.
- *Memory* is what the Activity Monitor shows, with all child processes, four to
  ten seconds after the launch, in windows of the size that each editor chooses.
  By then Remex has nothing to do and gives back what it needs only for drawing.
  While you type it takes about 20 MB more, and while you scroll about 35 MB,
  with short peaks of 50 MB: macOS keeps two or more pictures of a window then,
  each of 13 MB in a window of this size. In one that fills the screen of the
  MacBook the 100 lines take 37 MB. A minimized window does not count its picture, which macOS
  may take when it needs the memory. The numbers depend on the state of the
  system: measured again on December 26, the first five rows were 34 to 43 MB in
  Remex, also in the version of the table, and 159 to 166 MB in Sublime Text, or
  503 MB with the log. Support for Python plugins adds 16 MB, once
  there is such a plugin.
- The times of keys are medians of 7 to 24 presses. Differences of a few
  milliseconds, as for Find, mean nothing. The minimap of Zed is off by default,
  as in the other rows; with it the first change comes after 33 to 55 ms, and
  without it the last one after 57 ms. Smooth scrolling after Page Down ends
  after about 140 ms in Remex, 160 ms in Sublime Text and 50 ms in Zed. With
  `"animation_enabled": false` it is 20 ms in Remex and 48 ms in Sublime Text.
- With ↓ or Page Down pressed 60 times per second, Remex and Zed both show 60
  frames per second.
- To start and open a Rust file with 60,000 lines, with all of its colors, takes
  0.44 s of processor time in Remex, 1.0 s in Sublime Text and 1.4 s in Zed. For
  one with 1,300 lines it is 0.21 s, 0.61 s and 0.86 s.
- All keys but ↓ and Find, and processor time, were measured later than the rest,
  with little else running; so was Zed, but for Next tab. The first shortcut
  after a launch takes Remex about 47 ms.

`cargo run --release -p remex-mac --example startup -- PROGRAM FILE` measures
launch time and memory of any editor.

## Building

With a recent [Rust](https://rustup.rs) (1.100 was used) and the command line
tools of Xcode:

```sh
cargo run --release -p remex -- FILE   # try it
scripts/bundle.sh                      # makes target/Remex.app
cargo test --workspace
```

`remex --help` lists the options of the command line. The settings are in
`~/Library/Application Support/Remex`; `--home FOLDER` uses another place.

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
| `lua` | Plugins in Lua |
| `legacy` | Plugins in Python, in a process of their own |
| `remex` | The program |

## License

[MIT](LICENSE). The syntaxes in `packages/vendor` come from
[sublimehq/Packages](https://github.com/sublimehq/Packages) and have
[their own license](packages/vendor/LICENSE).

Remex is not connected to Sublime HQ. Sublime Text is their trademark.

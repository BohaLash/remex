# Remex

A small, fast, open-source text editor written in Rust. If Zed is VS Code
reimagined, Remex is Sublime Text reimagined.

![Remex with a file of its own source](assets/screenshot.png)

> Status: early. It is made for macOS 11 and later, and was tested on macOS 26
> with Apple silicon. Everything below the user interface is meant to be
> portable, but there are no apps for Linux and Windows yet.

- **Familiar.** The look, the key bindings, the menus and the commands are those
  you know from Sublime Text.
- **Uses Sublime packages.** Syntaxes, color schemes, themes, key maps, snippets,
  completions, menus, macros, build systems and settings work as they are, at
  full speed. *Import from Sublime Text* copies what you have.
- **Runs Python plugins too**, if you want: they are an optional download. See
  [Sublime Text packages](docs/sublime.md).
- **New plugins are written in Lua**, see [Plugins in Lua](docs/plugins.md).
- **Edits files of many gigabytes.** They stay on the disk, and only what you
  see and change is in memory.

## Numbers

| | Remex | Sublime Text 4215 | Zed 1.33.0 |
|---|--:|--:|--:|
| Size of the app | **4.7 MB** | 140 MB | 191 MB |
| Launch with a source file | **137 ms** | 278 ms | 252 ms |
| Memory with that file | **87 MB** | 164 MB | 141 MB |
| Launch with a log of 200 MB | **147 ms** | 280 ms | 536 ms |
| Memory with that log | **100 MB** | 509 MB | 731 MB |
| Launch with a log of 1 GB | **167 ms** | 575 ms | not measured |
| Memory with that log | **98 MB** | 1557 MB | not measured |
| Launch with a log of 4.3 GB | 186 ms | not measured | not measured |
| Memory with that log | 106 MB | not measured | not measured |
| From a key to the screen | 33 to 37 ms | 39 ms | 33 to 35 ms |

Measured on a MacBook Air with an M1 and 8 GB of memory, macOS 26, December 2026.
Each editor had an empty folder for its settings; Zed ran without language
servers and AI. How to read this:

- *Launch* is the median time from starting the process until its window is on
  the screen, with files already in the cache of the system. It does not tell
  when the text of a large file is complete, which Sublime Text loads after
  that. The first launch of a series took longer: up to 0.6 s in Remex, 0.4 s in
  Sublime Text and 0.6 s in Zed. The computer was not restarted for it, so
  there is no number for a truly cold start.
- *Memory* is what the Activity Monitor shows, with all child processes, some
  seconds after the launch. The windows had the size each editor chose; that of
  Zed was the largest.
- *From a key to the screen* is the median of 80 keys on a display with 60 Hz.
  About 15 ms of it pass before an editor gets the key. Typing is on a par with
  Zed and a little faster than in Sublime Text; the differences are smaller
  than one frame.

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

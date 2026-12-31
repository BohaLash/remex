# Rustfmt

The package **Remex Rustfmt** formats Rust with
[rustfmt](https://github.com/rust-lang/rustfmt), which comes with Rust. Install it with
**Packages: Install**. Its commands are in the command palette:

| Command | |
|---|---|
| **Rustfmt: Format File** | Formats the whole file: `cmd+k`, `cmd+f` in Rust files |
| **Rustfmt: Toggle Format on Save** | Formats files whenever you save them, or no longer |
| **Rustfmt: Settings** | |

The result is the same as with `cargo fmt`: the edition comes from `Cargo.toml`, also
from that of the workspace, and the style from `rustfmt.toml`. Files that are not saved
yet work, too.

Only what differs is changed, so the cursor stays at its word, and it is one step for
undo. If something is wrong, nothing changes: the cursor goes to the mistake, and the
status bar says what it is.

## Format on save

This is off at first, as a project that was never formatted would get changes
everywhere. If a file cannot be formatted, or if that takes too long, it is saved as it
is, and the status bar says so. **Save All** formats, too, but not a file that is saved
because you close it, leave the window or run a build.

The package [Language servers](lsp.md) can also format on save. For Rust it uses
rustfmt as well, so switch on only one of them. This one needs no server, and is ready
at once.

## Large files

You can go on working while a large file is formatted, also if it is so large that it
stays on the disk. If you change its text meanwhile, formatting stops.

rustfmt itself needs much for them: about 45 times the size of the file as memory, and
more than half a second for each MB. So files over 32 MB are not formatted, unless you
set a higher `max_size`. Files over about 3 MB take longer than saving waits: format
them with the command, or set a higher `save_timeout`.

## Settings

| Setting | |
|---|---|
| `format_on_save` | `false` at first |
| `command` | The program and more options for it, such as `["rustfmt", "--config", "max_width=120"]` |
| `edition` | For files that belong to no Cargo project. The default is `"2024"` |
| `max_size` | The largest file that is formatted, in MB. The default is `32` |
| `save_timeout` | How long saving waits at most, in milliseconds. The default is `2000` |

The program is looked up like in your terminal, but never in the folders that are open.
If a project needs a version of Rust that is not installed, rustup would load it from
the internet. Here it does not, and the status bar says what is missing.

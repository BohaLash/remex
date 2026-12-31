# Roadmap

Plans, not promises: there are no dates, and the order may change. Whatever comes
has to keep Remex small and fast.

## Platforms

- [x] macOS
- [ ] Linux. Everything below the user interface is meant to work there already;
      windows, fonts and drawing are missing.
- [ ] Windows
- [ ] BSD systems, such as FreeBSD and OpenBSD, building on the Linux version

## Native plugins

Written in [Lua](docs/plugins.md), so they need no Python. Each is optional, and
installed as a [package](docs/packages.md).

- [x] [**Language servers**](docs/lsp.md): completions, errors, fixes, formatting,
      renaming and running tests
- [x] **[Rustfmt](docs/rustfmt.md)**: formats Rust, also on save
- [ ] **Format on save** with other usual tools, such as Prettier
- [ ] **EditorConfig**: indentation and line endings from `.editorconfig`
- [x] **[Git](docs/git.md)**: blame, and staging single changes
- [x] **[Markdown preview](docs/markdown.md)**
- [x] **[CSV](docs/csv.md)**: aligned columns, and work as with a table: sort,
      filter, move, add and delete columns. Colors for the columns are built in
      already.
- [x] **[JSON](docs/json.md)**: format and minify, also very large files

Ideas are welcome: please open an issue.

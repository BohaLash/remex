# Remex

A small, fast, open-source text editor written in Rust. If Zed is VS Code
reimagined, Remex is Sublime Text reimagined.

> Status: early development.

## Goals

- Start faster, respond faster and take less disk space than Sublime Text and Zed.
- Keep the simple, familiar Sublime look and key bindings.
- Use Sublime Text packages. Everything that is configuration (syntaxes, color
  schemes, themes, key maps, snippets, menus, build systems) works natively.
  Python plugins run through an optional *legacy plugin support* add-on.
- Native plugins are written in Lua.
- Edit files of many gigabytes without loading them into memory.

## License

[MIT](LICENSE)

#!/bin/sh
# Refreshes the vendored language packages from the official repository.
# Only configuration files are taken: no Python plugins, no menus for their
# commands, and no tests.
set -eu
cd "$(dirname "$0")/.."
commit=${1:-$(cat packages/COMMIT)}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git -C "$work" init -q
git -C "$work" fetch -q --depth 1 https://github.com/sublimehq/Packages.git "$commit"
git -C "$work" checkout -q FETCH_HEAD
rm -rf packages/vendor
mkdir -p packages/vendor
(cd "$work" && find . -type f \
    \( -name '*.sublime-*' -o -name '*.tmPreferences' -o -name '*.tmLanguage' \) \
    ! -path '*/tests/*' ! -name 'syntax_test*' ! -name '*.sublime-menu' -print0 |
    tar -cf - --null -T -) | tar -xf - -C packages/vendor
cp "$work/LICENSE" packages/vendor/LICENSE
git -C "$work" rev-parse HEAD > packages/COMMIT
echo "synced $(find packages/vendor -type f | wc -l | tr -d ' ') files from $(cat packages/COMMIT)"

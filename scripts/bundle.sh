#!/bin/sh
# Builds Remex.app: scripts/bundle.sh [folder] [target…]
# With several targets, such as aarch64-apple-darwin x86_64-apple-darwin, the
# program runs on all of them.
set -eu
cd "$(dirname "$0")/.."
out=${1:-target}
[ $# -gt 0 ] && shift
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
# Packages go into the app only once, also if it has two programs.
export REMEX_RESOURCES="$PWD/target/resources"

programs=
if [ $# -eq 0 ]; then
	cargo build --release -p remex
	programs=target/release/remex
else
	for target in "$@"; do
		# Rust makes much bigger programs for Intel. Copying fewer functions into
		# others takes 0.5 MB off, and makes nothing more than some 4% slower.
		case $target in x86_64-*) flags="-Cllvm-args=-inline-threshold=50" ;; *) flags= ;; esac
		RUSTFLAGS="${RUSTFLAGS:-} $flags" cargo build --release -p remex --target "$target"
		programs="$programs target/$target/release/remex"
	done
fi

app="$out/Remex.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# shellcheck disable=SC2086
if [ $# -gt 1 ]; then lipo -create -output "$app/Contents/MacOS/remex" $programs
else cp $programs "$app/Contents/MacOS/remex"; fi
# Plugins look for the command of Sublime Text here.
mkdir -p "$app/Contents/SharedSupport/bin"
ln -s ../../MacOS/remex "$app/Contents/SharedSupport/bin/subl"
cp assets/icon.icns "$app/Contents/Resources/Remex.icns"
cp "$REMEX_RESOURCES/packages.pack" "$REMEX_RESOURCES/python.pack" "$app/Contents/Resources/"
python3 scripts/licenses.py > "$app/Contents/Resources/Licenses.txt"
sed "s/VERSION/$version/g" assets/Info.plist > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
# Without a certificate the signature only makes the program run here.
codesign --force --options runtime --sign "${CODESIGN_IDENTITY:--}" "$app"
du -sh "$app"

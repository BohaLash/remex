#!/bin/sh
# Makes the downloads: target/dist/Remex-{universal,apple,intel}.zip
# Needs 7-Zip, whose zip files are smaller than those of macOS, and both
# targets: rustup target add aarch64-apple-darwin x86_64-apple-darwin
set -eu
cd "$(dirname "$0")/.."
limit=5000000
dist=$PWD/target/dist
rm -rf "$dist"
mkdir -p "$dist"

release() {
	name=$1
	shift
	sh scripts/bundle.sh "$dist/$name" "$@"
	(cd "$dist/$name" && 7z a -tzip -mx=9 -mfb=258 -mpass=15 -snl "../Remex-$name.zip" Remex.app > /dev/null)
	size=$(wc -c < "$dist/Remex-$name.zip")
	echo "Remex-$name.zip: $size bytes"
	[ "$size" -lt "$limit" ] || { echo "That is more than $limit bytes." >&2; exit 1; }
}

release universal aarch64-apple-darwin x86_64-apple-darwin
release apple aarch64-apple-darwin
release intel x86_64-apple-darwin

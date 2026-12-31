#!/bin/sh
# Makes the downloads for Linux: target/dist/Remex-linux-<processor>.tar.gz and
# .deb. They work where glibc is at least as new as here.
# scripts/linux.sh [processor], such as x86_64 or aarch64. Another one than that
# of this computer needs a compiler and a Rust target for it.
set -eu
cd "$(dirname "$0")/.."
id=io.github.bohalash.remex
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
processor=${1:-$(uname -m)}
target=$processor-unknown-linux-gnu
dist=$PWD/target/dist
all=$dist/remex-$version
files=$all/files

# All of this only makes the program smaller. What draws and what colors text is
# still made for speed, and nothing that was measured got slower.
export CARGO_PROFILE_RELEASE_OPT_LEVEL=2
small() { for name; do echo "--config profile.release.package.$name.opt-level=\"s\""; done; }
# These run so seldom that only their size counts.
tiny() { for name; do echo "--config profile.release.package.$name.opt-level=\"z\""; done; }
flags="-Clink-arg=-Wl,--no-eh-frame-hdr,-T,$PWD/scripts/linux.ld"
case $processor in
	x86_64) deb=amd64 flags="$flags -Cllvm-args=-inline-threshold=50 -Clink-arg=-Wl,--icf=all" ;;
	aarch64) deb=arm64 ;;
	*) deb=$processor ;;
esac
# shellcheck disable=SC2046
RUSTFLAGS="${RUSTFLAGS:-} $flags" cargo build --release -p remex --target "$target" \
	$(small remex-editor remex-ui remex-theme) \
	$(tiny remex-store remex-legacy remex-lua mlua x11rb x11rb-protocol xim xim-parser \
		wayland-client wayland-backend wayland-protocols)

rm -rf "$all" "$dist/deb"
share=$files/share
mkdir -p "$files/bin" "$share/applications" "$share/metainfo" "$share/icons/hicolor/scalable/apps" "$share/doc/remex"
cp "target/$target/release/remex" "$files/bin/remex"
cp "assets/linux/$id.desktop" "$share/applications/"
date=$(date -u -d "@${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}" +%F)
sed "s/VERSION/$version/; s/DATE/$date/" "assets/linux/$id.metainfo.xml" > "$share/metainfo/$id.metainfo.xml"
cp assets/icon.svg "$share/icons/hicolor/scalable/apps/$id.svg"
python3 scripts/licenses.py "$target" > "$share/doc/remex/copyright"
cp assets/linux/install.sh "$all/"
chmod -R u=rwX,go=rX "$all"

owner="--owner=0 --group=0 --sort=name"
# shellcheck disable=SC2086
tar -C "$dist" $owner -cf - "remex-$version" | gzip -9n > "$dist/Remex-linux-$processor.tar.gz"

if command -v dpkg-deb > /dev/null; then
	mkdir -p "$dist/deb/DEBIAN"
	cp -r "$files" "$dist/deb/usr"
	libc=$(objdump -T "$files/bin/remex" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)
	cat > "$dist/deb/DEBIAN/control" <<-END
		Package: remex
		Version: $version
		Architecture: $deb
		Maintainer: BohaLash <BohaLash@users.noreply.github.com>
		Installed-Size: $(du -sk "$dist/deb/usr" | cut -f1)
		Depends: libc6 (>= ${libc#GLIBC_}), libgcc-s1, libfontconfig1, libfreetype6, libxkbcommon0
		Recommends: curl, libcairo2, libgdk-pixbuf-2.0-0, libharfbuzz0b, libhunspell-1.7-0, libxkbcommon-x11-0, xdg-desktop-portal, xdg-utils
		Suggests: hunspell-dictionary
		Section: editors
		Priority: optional
		Homepage: https://github.com/BohaLash/remex
		Description: lightweight, fast text editor
		 Remex starts at once, takes little memory, and opens files of many gigabytes.
		 It reads the packages, themes, syntaxes and key bindings that were made for
		 Sublime Text.
	END
	dpkg-deb --root-owner-group -Zxz -z9 --build "$dist/deb" "$dist/Remex-linux-$processor.deb" > /dev/null
	rm -r "$dist/deb"
fi

check() {
	echo "$(basename "$1"): $(wc -c < "$1") bytes"
	[ "$(wc -c < "$1")" -lt "$2" ] || { echo "That is more than $2 bytes." >&2; exit 1; }
}
check "$files/bin/remex" 5000000
for file in "$dist"/Remex-linux-*; do check "$file" 3500000; done

#!/bin/sh
# Installs Remex for you: ./install.sh
# For everyone: sudo ./install.sh /usr/local
# To remove it: ./install.sh --remove [/usr/local]
set -eu
remove=
if [ "${1:-}" = --remove ]; then remove=1; shift; fi
to=${1:-$HOME/.local}
case $to in
	/*) ;;
	-*) sed -n 's/^# //p' "$0"; exit 2 ;;
	*) to=$PWD/${to#./} ;;
esac
cd "$(dirname "$0")"

(cd files && find . -type f) | while read -r file; do
	if [ "$remove" ]; then
		rm -f "$to/$file"
	else
		mkdir -p "$(dirname "$to/$file")"
		# A program that runs cannot be written to, but replaced.
		cp "files/$file" "$to/$file.new"
		mv -f "$to/$file.new" "$to/$file"
	fi
done
if [ "$remove" ]; then rmdir "$to/share/doc/remex" 2> /dev/null || true
else
	# Desktops may start programs without your PATH.
	entry=$to/share/applications/io.github.bohalash.remex.desktop
	sed "s|^Exec=remex|Exec=\"$to/bin/remex\"|" "$entry" > "$entry.new"
	mv -f "$entry.new" "$entry"
fi
# Desktops notice the change sooner that way.
update-desktop-database "$to/share/applications" 2> /dev/null || true
touch "$to/share/icons/hicolor" 2> /dev/null || true
gtk-update-icon-cache -q -t -f "$to/share/icons/hicolor" 2> /dev/null || true

if [ "$remove" ]; then echo "Remex was removed. Your settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/remex."
else
	echo "Remex was installed in $to."
	case ":$PATH:" in *":$to/bin:"*) ;; *) echo "Add $to/bin to your PATH to start it as \`remex\` in a terminal." ;; esac
fi

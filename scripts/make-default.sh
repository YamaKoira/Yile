#!/usr/bin/env bash
# Makes Yile the default app for folders (inode/directory), in ~/.config/mimeapps.list.
# restore-default.sh gives folders back to Dolphin. (Done by hand: xdg-mime needs qtpaths
# on Plasma, which Plasma 6 doesn't ship under that name.)
set -euo pipefail

set_default() {
    local list="${XDG_CONFIG_HOME:-$HOME/.config}/mimeapps.list"
    mkdir -p "$(dirname "$list")"
    touch "$list"
    local tmp
    tmp=$(mktemp)
    awk -v mime="$1" -v app="$2" '
        /^\[/ { section = $0; print; if (section == "[Default Applications]" && app != "") { print mime "=" app ";"; done = 1 } next }
        section == "[Default Applications]" { split($0, kv, "="); if (kv[1] == mime) next }
        { print }
        END { if (!done && app != "") { print ""; print "[Default Applications]"; print mime "=" app ";" } }
    ' "$list" > "$tmp" && mv "$tmp" "$list"
    command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 >/dev/null 2>&1 || true
}

if [ "$(basename "$0")" = "restore-default.sh" ]; then
    APP=""
    [ -f /usr/share/applications/org.kde.dolphin.desktop ] && APP="org.kde.dolphin.desktop"
    set_default inode/directory "$APP"
    echo "Folders open in ${APP:-your desktop default file manager} again."
else
    set_default inode/directory yile.desktop
    echo "Yile now opens folders that other apps open."
    echo "(\"Show in folder\" in some apps asks Dolphin directly, over D-Bus; those still go to Dolphin.)"
    echo "Run restore-default.sh to go back."
fi

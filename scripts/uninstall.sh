#!/usr/bin/env bash
# Removes what install.sh put in place. Your settings, Yile's trash and folder icons are left alone
# (~/.config/yile, ~/.local/share/yile), and so are the .ycore folders on your drives.
set -euo pipefail

DATA="${XDG_DATA_HOME:-$HOME/.local/share}"

if pgrep -x yile >/dev/null 2>&1; then
    echo "Please close Yile before uninstalling."
    exit 1
fi

# Folders go back to Dolphin if Yile had them.
LIST="${XDG_CONFIG_HOME:-$HOME/.config}/mimeapps.list"
if [ -f "$LIST" ] && grep -q '^inode/directory=yile.desktop' "$LIST"; then
    bash "$(dirname "$(readlink -f "$0")")/restore-default.sh" || true
fi

rm -f "$HOME/.local/bin/yile" \
      "$DATA/applications/yile.desktop" \
      "$DATA/icons/hicolor/256x256/apps/yile.png" \
      "$HOME/.mozilla/native-messaging-hosts/yarn_host.json"
rm -rf "$DATA/yile/app"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DATA/applications" >/dev/null 2>&1 || true
fi

echo "Yile was uninstalled."

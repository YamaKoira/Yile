#!/usr/bin/env bash
# Installs Yile for the current user (no root needed):
#   ~/.local/share/yile/app/   yile, yarn-host (Yarn's helper), Templates, these scripts
#   ~/.local/bin/yile          a link to it, so "yile" works in a terminal
#   a menu entry and the icon, and Yarn's helper registered with Firefox.
#
#   scripts/install.sh                install, then ask whether Yile should open folders
#   scripts/install.sh --set-default  install and make Yile the default file manager (no questions)
#   scripts/install.sh --no-default   install only (no questions)
#
# Takes the programs from beside this script, or from ../target/release (build.sh).
set -euo pipefail

HERE="$(dirname "$(readlink -f "$0")")"

DEFAULT=ask
for arg in "$@"; do
    case "$arg" in
        --set-default) DEFAULT=yes ;;
        --no-default) DEFAULT=no ;;
        *) echo "Unknown option: $arg" >&2; exit 1 ;;
    esac
done

FROM=""
for dir in "$HERE" "$HERE/../target/release"; do
    if [ -f "$dir/yile" ]; then
        FROM="$(readlink -f "$dir")"
        break
    fi
done
if [ -z "$FROM" ]; then
    echo "ERROR: yile was not found. Run build.sh first." >&2
    exit 1
fi

if pgrep -x yile >/dev/null 2>&1; then
    echo "Please close Yile before installing or upgrading (its open tabs are saved when it closes)."
    exit 1
fi

DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
APP="$DATA/yile/app"
BIN="$HOME/.local/bin"
DESKTOP="$DATA/applications/yile.desktop"
ICON_DIR="$DATA/icons/hicolor/256x256/apps"
HOSTS="$HOME/.mozilla/native-messaging-hosts"

mkdir -p "$APP" "$BIN" "$DATA/applications" "$ICON_DIR"

echo "Installing from $FROM"
install -m 755 "$FROM/yile" "$APP/yile"
ln -sf "$APP/yile" "$BIN/yile"
for script in install.sh uninstall.sh make-default.sh restore-default.sh; do
    [ -f "$HERE/$script" ] && install -m 755 "$HERE/$script" "$APP/$script"
done

# Templates for the New menu (next to the program, like on Windows).
for templates in "$FROM/Templates" "$HERE/../Templates"; do
    if [ -d "$templates" ]; then
        mkdir -p "$APP/Templates"
        cp -r "$templates/." "$APP/Templates/"
        break
    fi
done

# The folder icon library (right-click a folder > Folder icon). Your own ones are in ~/.config/yile/Icons.
for icons in "$FROM/Icons" "$HERE/../Icons"; do
    if [ -d "$icons" ]; then
        mkdir -p "$APP/Icons"
        cp -r "$icons/." "$APP/Icons/"
        break
    fi
done

# The icon: beside this script (a release folder) or in the source tree. It's kept beside the program and the
# menu entry names it by its full path, so no icon theme lookup (or stale icon cache) can lose it.
ICON=""
for icon in "$FROM/yile.png" "$HERE/yile.png" "$HERE/../assets/yile.png" "$HERE/../yile.png"; do
    if [ -f "$icon" ]; then
        install -m 644 "$icon" "$APP/yile.png"
        install -m 644 "$icon" "$ICON_DIR/yile.png"
        ICON="$APP/yile.png"
        break
    fi
done
if [ -z "$ICON" ]; then
    echo "Note: yile.png wasn't found (looked beside this script and in assets/), so the menu entry has no icon."
    ICON=yile
fi

cat > "$DESKTOP" <<DESKTOP_ENTRY
[Desktop Entry]
Type=Application
Name=Yile
GenericName=File Manager
Comment=A fast, local-only file manager
Exec=$APP/yile %f
TryExec=$APP/yile
Icon=$ICON
Terminal=false
Categories=System;FileTools;FileManager;
StartupWMClass=yile
MimeType=inode/directory;
DESKTOP_ENTRY

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DATA/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$DATA/icons/hicolor" >/dev/null 2>&1 || true
fi
# Plasma's menu reads its own cache of menu entries.
if command -v kbuildsycoca6 >/dev/null 2>&1; then
    kbuildsycoca6 >/dev/null 2>&1 || true
fi

# Yarn's helper: the Firefox add-on talks to it.
if [ -f "$FROM/yarn-host" ]; then
    install -m 755 "$FROM/yarn-host" "$APP/yarn-host"
    mkdir -p "$HOSTS"
    cat > "$HOSTS/yarn_host.json" <<HOST
{
  "name": "yarn_host",
  "description": "Yarn (Firefox downloads to Yile)",
  "path": "$APP/yarn-host",
  "type": "stdio",
  "allowed_extensions": ["yarn@yile-yamakoira"]
}
HOST
    echo "Yarn's helper is registered with Firefox."
fi

case "$DEFAULT" in
    yes) bash "$HERE/make-default.sh" ;;
    ask)
        if [ -t 0 ]; then
            echo
            read -r -p "Make Yile the default file manager (other apps open folders in it)? [y/N] " answer || true
            case "$answer" in
                y|Y|yes|Yes) bash "$HERE/make-default.sh" ;;
            esac
        fi
        ;;
esac

echo
echo "Yile was installed to $APP"
case ":$PATH:" in
    *":$BIN:"*) ;;
    *) echo "Note: $BIN is not on your PATH (the menu entry still works)." ;;
esac

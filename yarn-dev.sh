#!/usr/bin/env bash
# Builds a TEST copy of Yarn into dist-dev/ (Linux; see yarn-dev.bat for the details):
#   dist-dev/yarn-host    the helper, answering only to the test add-on
#   dist-dev/extension/   "Yarn (dev)", to load in about:debugging
# and registers it with Firefox as "yarn_host_dev" (~/.mozilla/native-messaging-hosts).
# The test add-on prefers Reynard's / Niffler's test copies (their setup.sh) when those are set up.
#   ./yarn-dev.sh remove   takes the test copy away again.
set -euo pipefail
cd "$(dirname "$0")"

DEV_EXT_ID="yarn-dev@yile-yamakoira"
DEV_HOST="yarn_host_dev"
HOSTS="$HOME/.mozilla/native-messaging-hosts"

if [ "${1:-}" = "remove" ]; then
    rm -f "$HOSTS/$DEV_HOST.json"
    rm -rf dist-dev
    echo "The Yarn test copy is gone (remove \"Yarn (dev)\" in about:debugging too, if it's still loaded)."
    exit 0
fi

echo "== Building the test yarn-host and Yile =="
# Yile goes next to the test helper too: yarn-host uses the Yile beside it (for dragging downloads out, yile --drag),
# not an older installed one.
YARN_EXT_ID="$DEV_EXT_ID" cargo build --bin yarn-host --bin yile
mkdir -p dist-dev
cp -f target/debug/yarn-host dist-dev/yarn-host.new
mv -f dist-dev/yarn-host.new dist-dev/yarn-host
cp -f target/debug/yile dist-dev/yile.new
mv -f dist-dev/yile.new dist-dev/yile

echo "== Making the test add-on =="
rm -rf dist-dev/extension
cp -r yarn/extension dist-dev/extension
rm -f dist-dev/extension/icons/make-icons.py
python3 - "$DEV_EXT_ID" <<'PY'
import json, sys
p = "dist-dev/extension/manifest.json"
m = json.load(open(p))
m["name"] = "Yarn (dev)"
m["browser_action"]["default_title"] = "Yarn (dev)"
m["browser_specific_settings"]["gecko"]["id"] = sys.argv[1]
open(p, "w").write(json.dumps(m, indent=2) + "\n")
PY

echo "== Registering the test helper with Firefox =="
mkdir -p "$HOSTS"
python3 - "$HOSTS/$DEV_HOST.json" "$DEV_HOST" "$PWD/dist-dev/yarn-host" "$DEV_EXT_ID" <<'PY'
import json, sys
out, name, exe, ext = sys.argv[1:]
json.dump({"name": name, "description": "Yarn helper (test copy)", "path": exe, "type": "stdio", "allowed_extensions": [ext]}, open(out, "w"), indent=2)
PY

echo
dist-dev/yarn-host version
echo
echo "Test copy ready. In Firefox open about:debugging#/runtime/this-firefox,"
echo "choose \"Load Temporary Add-on\" and pick dist-dev/extension/manifest.json"
echo "It shows up as \"Yarn (dev)\". After changes: run this again, then press Reload there."

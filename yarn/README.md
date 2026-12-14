# Yarn

A thread connecting Firefox to Yile. Yarn is a toolbar button that shows your last 10 Firefox downloads, a bit
denser than Firefox's own panel, and uses Yile where Firefox would use Explorer.

- **Click a download** to open it. While it's still downloading, a click makes it open when done ("Opens when done
  · 12 s"); click again to cancel that.
- **Folder button**: shows the file in Yile, selected and scrolled to. While downloading: shows it once it's done.
- **✕** cancels a running download. Failed or cancelled ones: click to try again. Paused: click to resume.
- **Clear** removes finished, failed and cancelled downloads from Firefox's list (the files stay where they are),
  like Firefox's own "Clear Downloads".
- **Show all downloads** opens Firefox's downloads page.
- **Drag a finished download** out of the list into another program: a browser tab (VirusTotal), Explorer, Yile, a
  chat app. A Niffler gallery of several files drags its folder; everything else drags the file. A web page can't
  start a real file drag, so yarn-host starts `yile --drag <file>`: a small window under the mouse that carries the
  drag on: it follows the mouse until it's ready, takes over the press and steps aside, and from there it's Windows'
  own drag (the file name next to the cursor). If you had already let go, it stays as a tile to drag from; Esc, a right-click or × closes it, and it closes by itself after 30 seconds
  unused. Needs Yile installed.
- With Reynard's downloads listed, one that saved several files (a playlist, a post with more than one video) shows one
  entry per file ("2 of 3"), each opening and showing its own file (Reynard 0.8.12 or newer).
- The **icon** is grey when idle, orange while downloading, green when something finished and red when something
  failed (green for 5 seconds, red for 10, like Reynard and Niffler).
- Pictures: images and videos show a thumbnail and programs (.exe) their own icon, as in Explorer. Other files get
  Firefox's icon for their type.

Firefox's own download panel and Save As window are untouched; Yarn only sits beside them. Files opened or shown
from Firefox's own panel still go to Explorer: add-ons can't change that.

## Parts

| Folder              | What                                                                                     |
|---------------------|------------------------------------------------------------------------------------------|
| `yarn/extension/`   | The Firefox add-on (Firefox only).                                                       |
| `yarn/host/`        | `yarn-host.exe`, the small helper Firefox starts for the add-on: it opens files, starts `yile --tab <file>` and `yile --drag <file>`, makes the file pictures and opens Firefox's downloads page (add-ons may not open `about:downloads` themselves). |

`make-release.bat` builds `yarn-host.exe` together with `yile.exe` into `release\`, with the add-on packed as
`release\Yarn-extension-<version>.zip`. Yarn's version follows Yile's.

## Installing

1. Run `release\install.bat` (it has `yarn-host.exe` beside it). It copies `yarn-host.exe` into
   `C:\Program Files\Yile`, writes `yarn_host.json` there, and registers it with Firefox
   (`HKLM\Software\Mozilla\NativeMessagingHosts\yarn_host`). `uninstall.bat` removes that again.
2. Add the add-on to Firefox:
   - **Signed, ready to install:** each release on the [Releases page](https://github.com/YamaKoira/Yile/releases)
     has the Mozilla-signed Yarn `.xpi` attached. Open it in Firefox (or drag it onto a Firefox window) and confirm.
   - **Trying it out (any Firefox):** `about:debugging#/runtime/this-firefox`, *Load Temporary Add-on*, pick
     `yarn/extension/manifest.json`. It's gone when Firefox closes.
   - **Signing your own build:** upload `Yarn-extension-<version>.zip` to addons.mozilla.org as an *unlisted*
     add-on and install the signed file you get back. (Developer Edition / Nightly / ESR can also install the zip unsigned with
     `xpinstall.signatures.required` set to `false`.)

Without `yarn-host`, the list still works, but opening and showing fall back to Firefox's own way (Explorer) and the
popup says so.

## Icons

`yarn/extension/icons/make-icons.py` draws them: one file per state (idle, working, finished, error), each with a
cream tray for dark toolbars and a slate one for light toolbars. The add-on picks the tray by Firefox's theme.

## Test copy (no signing needed)

`yarn-dev.bat` (Linux: `./yarn-dev.sh`) builds a test copy into `dist-dev\`, beside the installed Yarn:

- `dist-dev\yarn-host.exe`, which answers only to the test add-on, registered with Firefox as `yarn_host_dev`
  (one HKCU registry key, no admin rights).
- `dist-dev\extension\`, the add-on as **Yarn (dev)**: load `dist-dev\extension\manifest.json` with *Load Temporary
  Add-on* in `about:debugging`. After changes, run the script again and press *Reload* there.

The test copy uses Reynard's and Niffler's test copies (their `setup.bat` / `setup.sh`, Reynard 0.8.10 and Niffler
0.5.8 or newer) whenever those are set up, and then ignores the everyday Reynard and Niffler entirely. Without them it
falls back to the everyday ones. The settings view says "test copy" next to whichever one answers.
The real Yarn never touches the test copies.

`yarn-dev.bat remove` takes the test copy away again. `make-release.bat` always builds the real yarn-host.

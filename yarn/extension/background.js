// Yarn's background: keeps the toolbar icon's colour in step with Firefox's downloads, and does "open when done" /
// "show in Yile when done" once a download finishes (the popup may be closed by then).
//
//   orange  something is downloading
//   green   a download finished since you last opened the popup
//   red     a download failed since you last opened the popup
//   grey    nothing going on

"use strict";

const HOST = "yarn_host";
const host = (msg) => browser.runtime.sendNativeMessage(HOST, msg);

// Download id -> "open" | "show": what to do when it finishes (asked for in the popup while it was running).
const whenDone = new Map();
// "finished" | "error" | null: shown until the popup is opened.
let unseen = null;
// File pictures from yarn-host, by path + size + finish time (so a replaced file gets a new one).
const pictures = new Map();

const darkToolbar = window.matchMedia("(prefers-color-scheme: dark)");

async function updateIcon() {
  let running = [];
  try {
    running = await browser.downloads.search({ state: "in_progress" });
  } catch (_) {}
  const active = running.filter((d) => !d.paused).length;
  const state = active ? "working" : unseen || "idle";
  const tray = darkToolbar.matches ? "dark" : "light";
  browser.browserAction.setIcon({ path: `icons/yarn-${state}-${tray}.svg` });
  const title = {
    working: `Yarn: ${active} downloading`,
    finished: "Yarn: download finished",
    error: "Yarn: a download failed",
    idle: "Yarn",
  }[state];
  browser.browserAction.setTitle({ title });
}

async function finished(id) {
  if (unseen !== "error") unseen = "finished";
  const want = whenDone.get(id);
  whenDone.delete(id);
  if (!want) return;
  const [d] = await browser.downloads.search({ id });
  if (!d) return;
  try {
    const reply = await host({ type: want, path: d.filename });
    if (!reply || !reply.ok) throw new Error(reply && reply.error);
  } catch (_) {
    // No yarn-host: Firefox's own way (Explorer for "show"; opening may be refused without a click).
    if (want === "show") browser.downloads.show(id).catch(() => {});
    else browser.downloads.open(id).catch(() => {});
  }
}

browser.downloads.onCreated.addListener(() => updateIcon());

browser.downloads.onErased.addListener((id) => {
  whenDone.delete(id);
  updateIcon();
});

browser.downloads.onChanged.addListener(async (delta) => {
  if (delta.state && delta.state.current === "complete") {
    await finished(delta.id);
  } else if (delta.state && delta.state.current === "interrupted") {
    whenDone.delete(delta.id);
    const [d] = await browser.downloads.search({ id: delta.id });
    // Cancelling it yourself isn't a failure.
    if (d && d.error && d.error !== "USER_CANCELED") unseen = "error";
  }
  if (delta.state || delta.paused) updateIcon();
});

darkToolbar.addEventListener("change", updateIcon);

async function picturesFor(items) {
  const out = {};
  const missing = [];
  for (const it of items) {
    if (pictures.has(it.key)) out[it.path] = pictures.get(it.key);
    else missing.push(it);
  }
  if (missing.length) {
    let got = {};
    try {
      const reply = await host({ type: "icons", paths: missing.map((it) => it.path), size: 64 });
      if (reply && reply.ok) got = reply.icons || {};
    } catch (_) {
      return out; // no yarn-host: Firefox's own type icons are used
    }
    for (const it of missing) {
      // null = yarn-host had nothing for it: don't ask again, use Firefox's icon for the type.
      const url = got[it.path] || null;
      pictures.set(it.key, url);
      out[it.path] = url;
    }
  }
  return out;
}

browser.runtime.onMessage.addListener((msg) => {
  switch (msg && msg.type) {
    case "seen":
      unseen = null;
      updateIcon();
      return Promise.resolve(true);
    case "whenDone":
      if (msg.what) whenDone.set(msg.id, msg.what);
      else whenDone.delete(msg.id);
      return Promise.resolve(true);
    case "pending":
      return Promise.resolve(Object.fromEntries(whenDone));
    case "pictures":
      return picturesFor(msg.items || []);
  }
  return undefined;
});

updateIcon();

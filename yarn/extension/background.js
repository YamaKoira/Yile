// Yarn's background: keeps the toolbar icon's colour in step with the downloads, does "open when done" /
// "show in Yile when done" once a Firefox download finishes, and (when turned on in the settings) keeps an eye on
// Reynard's and Niffler's download lists too.
//
//   orange  something is downloading (Firefox, or Reynard / Niffler when they're listed)
//   green   a download just finished (5 seconds, like Reynard and Niffler)
//   red     a download just failed (10 seconds)
//   grey    nothing going on

"use strict";

// The test copy (Yile's yarn-dev.bat, "Yarn (dev)") has its own ID and its own yarn-host in dist-dev.
const DEV = browser.runtime.id.startsWith("yarn-dev@");
const HOST = DEV ? "yarn_host_dev" : "yarn_host";
const host = (msg) => browser.runtime.sendNativeMessage(HOST, msg);
const SOURCES = {
  reynard: { host: "io.reynard.host", name: "Reynard", chosen: null },
  niffler: { host: "io.niffler.host", name: "Niffler", chosen: null },
};

// The test copy uses Reynard's / Niffler's test copies (their setup.bat, "io.….host.dev") whenever those are
// registered, and then ignores the everyday ones entirely. The real Yarn only ever uses the everyday ones.
async function hostFor(src) {
  const s = SOURCES[src];
  if (!DEV) return s.host;
  if (s.chosen) return s.chosen;
  const dev = s.host + ".dev";
  try {
    await browser.runtime.sendNativeMessage(dev, { type: "ping" });
    s.chosen = dev;
  } catch (e) {
    // Registered but refusing (too old, doesn't let Yarn in) still counts: never fall back to the everyday one then.
    s.chosen = /no such native application|not found/i.test(String((e && e.message) || e)) ? s.host : dev;
  }
  return s.chosen;
}
const ask = async (src, msg) => browser.runtime.sendNativeMessage(await hostFor(src), msg);

// Firefox download id -> "open" | "show": what to do when it finishes (asked for in the popup while it was running).
const whenDone = new Map();
// "finished" | "error" | null: shown for a few seconds (as Reynard and Niffler do), or until the popup is opened.
let unseen = null;
let unseenAt = 0;
let fadeTimer = null;
const HOLD_MS = { finished: 5000, error: 10000 };

function flash(state) {
  // A failure isn't covered up by something finishing right after it.
  if (state === "finished" && unseen === "error" && Date.now() - unseenAt < HOLD_MS.error) return;
  unseen = state;
  unseenAt = Date.now();
  clearTimeout(fadeTimer);
  fadeTimer = setTimeout(updateIcon, HOLD_MS[state] + 50);
}
// File pictures from yarn-host, by path + size + finish time (so a replaced file gets a new one).
const pictures = new Map();

// Reynard / Niffler: whether to list them, and their last answer.
const settings = { reynard: false, niffler: false };
const jobs = {};
for (const src of Object.keys(SOURCES)) jobs[src] = { at: 0, list: [], skew: 0, ok: null, error: "", version: "", statuses: null };
let pollTimer = null;

const darkToolbar = window.matchMedia("(prefers-color-scheme: dark)");

const jobBusy = (j) => j.status === "running" || j.status === "queued";

async function updateIcon() {
  let running = [];
  try {
    running = await browser.downloads.search({ state: "in_progress" });
  } catch (_) {}
  if (unseen && Date.now() - unseenAt >= HOLD_MS[unseen]) unseen = null;
  let active = running.filter((d) => !d.paused).length;
  for (const src of Object.keys(SOURCES)) if (settings[src]) active += jobs[src].list.filter(jobBusy).length;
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

function markFinished() {
  flash("finished");
}

async function finished(id) {
  markFinished();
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
  } else if ((delta.state && delta.state.current === "interrupted") || (delta.paused && !delta.paused.current)) {
    // Failed, cancelled or paused: Firefox calls all three "interrupted". A paused one still opens when it's done.
    // (Cancelling can look like a pause for a moment; `paused` going away again is the second half of it.)
    const [d] = await browser.downloads.search({ id: delta.id });
    const stopped = !d || (d.state === "interrupted" && !d.paused);
    if (stopped) whenDone.delete(delta.id);
    // Cancelling it yourself isn't a failure.
    if (stopped && delta.state && d && d.error && d.error !== "USER_CANCELED") flash("error");
  }
  if (delta.state || delta.paused) updateIcon();
});

darkToolbar.addEventListener("change", updateIcon);

// ---- Reynard / Niffler ------------------------------------------------------------------------------------------

/// Asks Reynard's / Niffler's helper for its list (at most once a second). Notices downloads that finished or
/// failed since the last look, for the icon.
async function fetchJobs(src, maxAge) {
  const c = jobs[src];
  if (Date.now() - c.at < maxAge) return c;
  c.at = Date.now();
  try {
    const r = await ask(src, { type: "jobs" });
    if (!r || !r.ok) throw new Error((r && r.error) || "no answer");
    c.list = r.jobs || [];
    c.skew = r.now ? Date.now() / 1000 - r.now : 0;
    c.ok = true;
    c.error = "";
    const now = new Map(c.list.map((j) => [j.id, j.status]));
    if (c.statuses) {
      for (const j of c.list) {
        const before = c.statuses.get(j.id);
        if (before === j.status) continue;
        if (j.status === "done") markFinished();
        else if (j.status === "error") flash("error");
      }
    }
    c.statuses = now;
  } catch (e) {
    c.list = [];
    c.ok = false;
    c.error = String((e && e.message) || e);
  }
  return c;
}

async function versionOf(src) {
  try {
    const r = await ask(src, { type: "ping" });
    jobs[src].version = (r && r.version) || "";
  } catch (_) {
    jobs[src].version = "";
  }
}

/// Looks at Reynard's / Niffler's lists every second while one of theirs is downloading (as their own add-ons do),
/// otherwise every 10 (and right away when they say a download started).
async function poll() {
  clearTimeout(pollTimer);
  pollTimer = null;
  const on = Object.keys(SOURCES).filter((src) => settings[src]);
  if (!on.length) return;
  for (const src of on) await fetchJobs(src, 900);
  updateIcon();
  const busy = on.some((src) => jobs[src].list.some(jobBusy));
  pollTimer = setTimeout(poll, busy ? 1000 : 10000);
}

async function loadSettings() {
  const s = await browser.storage.local.get(["show_reynard", "show_niffler"]);
  for (const src of Object.keys(SOURCES)) {
    settings[src] = !!s[`show_${src}`];
    if (!settings[src]) {
      jobs[src].list = [];
      jobs[src].statuses = null;
    }
  }
  updateIcon();
  poll();
}

browser.storage.onChanged.addListener(() => loadSettings());

// Reynard / Niffler say when they start a download (0.8.11 / 0.5.9 and newer): look right away, so the icon turns
// orange at once instead of at the next look (every 10 seconds when nothing is going on).
const NUDGERS = {
  "reynard@reynard-yamakoira": "reynard",
  "reynard-dev@reynard-yamakoira": "reynard",
  "niffler@niffler-yamakoira": "niffler",
  "niffler-dev@niffler-yamakoira": "niffler",
};
browser.runtime.onMessageExternal.addListener((msg, sender) => {
  const src = NUDGERS[sender && sender.id];
  if (!src || !msg || msg.type !== "started" || !settings[src]) return;
  jobs[src].at = 0;
  // The job shows up in their list a moment after the add-on hears back; look now and again shortly.
  poll();
  setTimeout(() => {
    jobs[src].at = 0;
    poll();
  }, 700);
});

// ---- pictures ------------------------------------------------------------------------------------------------------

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
      const reply = await host({ type: "icons", paths: missing.map((it) => it.path), size: 80 });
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

// ---- the popup's questions ----------------------------------------------------------------------------------------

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
    case "jobs":
      // Reynard's / Niffler's lists for the popup (fresh within a second).
      return (async () => {
        const out = {};
        for (const src of Object.keys(SOURCES)) {
          if (!settings[src]) continue;
          const c = await fetchJobs(src, 900);
          out[src] = { list: c.list, skew: c.skew, ok: c.ok, error: c.error };
        }
        updateIcon();
        if (!pollTimer) poll();
        return out;
      })();
    case "source": {
      // For the settings view: does it answer, and which version.
      const src = msg.src;
      if (!SOURCES[src]) return Promise.resolve(null);
      return (async () => {
        const c = jobs[src];
        SOURCES[src].chosen = null; // look again: a test copy may have been set up meanwhile
        c.at = 0;
        await fetchJobs(src, 0);
        await versionOf(src);
        const used = await hostFor(src);
        return { ok: c.ok, error: c.error, version: c.version, count: c.list.length, test: used.endsWith(".dev") };
      })();
    }
    case "job":
      // open / reveal / kill / retry / clear, sent to Reynard's or Niffler's own helper.
      if (!SOURCES[msg.src]) return Promise.resolve({ ok: false, error: "unknown" });
      // `file`: which of a Reynard download's files (one entry each); Reynard before 0.8.12 ignores it.
      return ask(msg.src, msg.id != null ? { type: msg.action, id: msg.id, ...(msg.file != null ? { file: msg.file } : {}) } : { type: msg.action })
        .then((r) => {
          jobs[msg.src].at = 0;
          return r;
        }, (e) => ({ ok: false, error: String((e && e.message) || e) }));
  }
  return undefined;
});

loadSettings();

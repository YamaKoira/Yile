// Yarn's popup: the last 10 downloads, like Firefox's own panel but denser. Optionally Reynard's and Niffler's
// downloads too (settings, the gear), read from their own helpers.
//
// Firefox downloads:
//   click: open it (still running: open it when it's done, click again to cancel that)
//   folder button: show it in Yile, selected (still running: show it when it's done)
//   X: cancel a running download. Failed or cancelled: click to try again. Paused: click to resume.
// Reynard / Niffler downloads:
//   click: open it, folder button: show it in Yile, X: cancel. These go to Reynard's / Niffler's own helper, so they
//   pick the same file their own popups do (Niffler: opens the first file, shows the last one). A Reynard download with
//   several files (a playlist, a post with more than one video) gets one entry per file.
// Dragging a finished entry out of the list drags the file into another program (a VirusTotal tab, Explorer...): a
// Niffler gallery of several files drags its folder. yarn-host hands the drag to Yile (`yile --drag`), because a web
// page can't start a real file drag.

"use strict";

const LIMIT = 10;
const HOST = browser.runtime.id.startsWith("yarn-dev@") ? "yarn_host_dev" : "yarn_host";
const SOURCES = {
  reynard: { host: "io.reynard.host", name: "Reynard" },
  niffler: { host: "io.niffler.host", name: "Niffler" },
};
const $ = (sel) => document.querySelector(sel);
const host = (msg) => browser.runtime.sendNativeMessage(HOST, msg);
const bg = (msg) => browser.runtime.sendMessage(msg);

const tiles = new Map(); // entry key -> tile
const speed = new Map(); // Firefox download id -> { bytes, time, rate }
const typeIcons = new Map(); // Firefox download id -> Firefox's icon for the file type
let pictures = {}; // path -> data URL from yarn-host (or null: none)
let pending = {}; // Firefox download id -> "open" | "show"
let settings = { reynard: false, niffler: false };
let jobs = {}; // "reynard" | "niffler" -> { list, skew, ok, error }, from the background
let timer = null;

// ---- small helpers ----------------------------------------------------------------------------------------------

function svg(paths) {
  const ns = "http://www.w3.org/2000/svg";
  const s = document.createElementNS(ns, "svg");
  s.setAttribute("viewBox", "0 0 16 16");
  for (const d of paths) {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    p.setAttribute("fill", "none");
    p.setAttribute("stroke", "currentColor");
    p.setAttribute("stroke-width", "1.4");
    p.setAttribute("stroke-linejoin", "round");
    p.setAttribute("stroke-linecap", "round");
    s.appendChild(p);
  }
  return s;
}
const FOLDER = ["M1.8 4.2v8.3a.8.8 0 0 0 .8.8h10.8a.8.8 0 0 0 .8-.8V6.1a.8.8 0 0 0-.8-.8H7.6L6.1 3.4H2.6a.8.8 0 0 0-.8.8z"];
const CROSS = ["M4.5 4.5l7 7", "M11.5 4.5l-7 7"];
const GEAR = [
  "M8 5.6a2.4 2.4 0 1 0 0 4.8a2.4 2.4 0 1 0 0-4.8z",
  "M6.9 1.5h2.2l.4 1.9 1.3.6 1.6-1.1 1.6 1.6-1.1 1.6.6 1.3 1.9.4v2.2l-1.9.4-.6 1.3 1.1 1.6-1.6 1.6-1.6-1.1-1.3.6-.4 1.9H6.9l-.4-1.9-1.3-.6-1.6 1.1-1.6-1.6 1.1-1.6-.6-1.3-1.9-.4V6.9l1.9-.4.6-1.3-1.1-1.6 1.6-1.6 1.6 1.1 1.3-.6z",
];

function size(bytes) {
  if (!(bytes >= 0)) return "";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let n = bytes;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return `${i === 0 ? n : n.toFixed(n < 10 ? 1 : 0)} ${units[i]}`;
}

function duration(ms) {
  const s = Math.max(1, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min`;
  return `${Math.floor(m / 60)} h ${m % 60} min`;
}

function hostOf(url) {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch (_) {
    return "";
  }
}

function when(ms) {
  if (!ms) return "";
  const t = new Date(ms);
  const today = new Date().toDateString() === t.toDateString();
  return today ? t.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : t.toLocaleDateString([], { day: "numeric", month: "short" });
}

function baseName(path) {
  return (path || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || path || "";
}

function banner(text) {
  const b = $("#banner");
  b.textContent = text || "";
  b.hidden = !text;
}

// Time left for a running Firefox download, from its recent speed (or Firefox's own estimate before we have one).
function timeLeft(d) {
  const now = Date.now();
  const s = speed.get(d.id);
  if (!s) {
    speed.set(d.id, { bytes: d.bytesReceived, time: now, rate: 0 });
  } else if (now - s.time >= 400) {
    const r = ((d.bytesReceived - s.bytes) * 1000) / (now - s.time);
    s.rate = s.rate ? s.rate * 0.7 + r * 0.3 : r;
    s.bytes = d.bytesReceived;
    s.time = now;
  }
  const rate = speed.get(d.id).rate;
  if (rate > 0 && d.totalBytes > 0) return { rate, left: ((d.totalBytes - d.bytesReceived) / rate) * 1000 };
  if (d.estimatedEndTime) return { rate: 0, left: Date.parse(d.estimatedEndTime) - now };
  return { rate, left: null };
}

// ---- entries: Firefox downloads and Reynard / Niffler jobs, in one shape ----------------------------------------

function fromFirefox(d) {
  return { key: `f:${d.id}`, src: "firefox", time: Date.parse(d.startTime) || 0, d };
}

function fromJob(src, j, skew) {
  return { key: `${src[0]}:${j.id}`, src, time: ((j.started || 0) + skew) * 1000, j };
}

// A finished Reynard download with several files: one entry per file (`fi` = its place in j.files), the last one on top.
function fromJobFiles(src, j, skew) {
  const files = (src === "reynard" && j.status === "done" && j.files) || [];
  if (files.length < 2) return [fromJob(src, j, skew)];
  return files.map((_, fi) => ({ ...fromJob(src, j, skew), key: `${src[0]}:${j.id}:${fi}`, fi })).reverse();
}

// Niffler saves galleries: how many files, and which one stands for it (the one its Open button opens).
const jobCount = (e) => (e.src === "niffler" ? (e.j.saved || 0) + (e.j.skipped || 0) : 1);
const jobFile = (e) => (e.src === "reynard" ? (e.fi != null ? e.j.files[e.fi] : e.j.file) : e.j.first || e.j.last || "");
const jobFolder = (e) => {
  const f = jobFile(e);
  return f ? f.replace(/[\\/][^\\/]*$/, "") : e.j.dir;
};
const jobRunning = (e) => e.j.status === "running" || e.j.status === "queued";

function jobName(e) {
  const j = e.j;
  // A gallery: its own folder's name (gallery-dl makes one per artist / post), with the file count below.
  if (e.src === "niffler" && jobCount(e) > 1) return baseName(jobFolder(e));
  return baseName(jobFile(e)) || j.site || hostOf(j.url) || j.url;
}

function describeJob(e) {
  const j = e.j;
  const by = SOURCES[e.src].name;
  switch (j.status) {
    case "queued":
      return { text: `Waiting · ${by}`, cls: "" };
    case "running":
      return { text: [j.progress || "Downloading", by].filter(Boolean).join(" · "), cls: "" };
    case "error":
      return { text: `Failed: ${(j.error || "").split("\n")[0] || "see " + by}`, cls: "failed" };
    case "cancelled":
      return { text: `Cancelled · ${by}`, cls: "" };
    default: {
      const of = e.fi != null ? `${e.fi + 1} of ${j.files.length}` : "";
      const what = e.src === "niffler" ? j.progress || (jobCount(e) > 1 ? `${jobCount(e)} files` : "") : [j.site || hostOf(j.url), of].filter(Boolean).join(" · ");
      const skew = (jobs[e.src] && jobs[e.src].skew) || 0;
      return { text: [what, when(((j.finished || j.started) + skew) * 1000)].filter(Boolean).join(" · "), cls: "" };
    }
  }
}

function describeFirefox(d) {
  if (d.state === "complete") {
    if (!d.exists) return { text: "File moved or missing", cls: "" };
    return { text: [size(d.fileSize >= 0 ? d.fileSize : d.totalBytes), hostOf(d.referrer || d.url), when(Date.parse(d.endTime))].filter(Boolean).join(" · "), cls: "" };
  }
  if (d.state === "interrupted") {
    const text = d.error === "USER_CANCELED" ? "Cancelled · click to try again" : "Failed · click to try again";
    return { text, cls: d.error === "USER_CANCELED" ? "" : "failed" };
  }
  const got = d.totalBytes > 0 ? `${size(d.bytesReceived)} of ${size(d.totalBytes)}` : size(d.bytesReceived);
  if (d.paused) return { text: `Paused · ${got} · click to resume`, cls: "" };
  const { rate, left } = timeLeft(d);
  const leftText = left != null && left > 0 ? duration(left) : "";
  const want = pending[d.id];
  if (want === "open") return { text: `Opens when done${leftText ? " · " + leftText : ""}`, cls: "waiting" };
  if (want === "show") return { text: `Shows in Yile when done${leftText ? " · " + leftText : ""}`, cls: "waiting" };
  return { text: [got, rate > 0 ? `${size(rate)}/s` : "", leftText ? `${leftText} left` : ""].filter(Boolean).join(" · "), cls: "" };
}

// ---- tiles ---------------------------------------------------------------------------------------------------------

function makeTile(key) {
  const el = document.createElement("div");
  el.className = "tile";
  const icw = document.createElement("div");
  icw.className = "icw";
  const ic = document.createElement("img");
  ic.className = "ic";
  ic.alt = "";
  const badge = document.createElement("img");
  badge.className = "badge";
  badge.alt = "";
  badge.hidden = true;
  icw.append(ic, badge);
  const txt = document.createElement("div");
  txt.className = "txt";
  const name = document.createElement("div");
  name.className = "name";
  const sub = document.createElement("div");
  sub.className = "sub";
  const bar = document.createElement("div");
  bar.className = "bar";
  bar.appendChild(document.createElement("i"));
  txt.append(name, sub, bar);
  const folder = document.createElement("button");
  folder.className = "btn folder";
  folder.appendChild(svg(FOLDER));
  const cancel = document.createElement("button");
  cancel.className = "btn cancel";
  cancel.title = "Cancel";
  cancel.appendChild(svg(CROSS));
  el.append(icw, txt, folder, cancel);
  const t = { el, parts: { ic, badge, name, sub, bar, folder, cancel }, e: null, icon: "", press: null, dragged: false };
  ic.draggable = false; // the picture would start the page's own (useless) drag
  badge.draggable = false;
  el.addEventListener("pointerdown", (ev) => {
    t.dragged = false;
    t.press = ev.button === 0 && !ev.target.closest("button") ? { x: ev.clientX, y: ev.clientY } : null;
  });
  el.addEventListener("pointermove", (ev) => {
    if (!t.press || !(ev.buttons & 1)) return (t.press = null);
    if (Math.hypot(ev.clientX - t.press.x, ev.clientY - t.press.y) < 6) return;
    t.press = null;
    const path = t.e && dragPath(t.e);
    if (!path) return;
    t.dragged = true; // no click (open) when the button comes up
    startDrag(path);
  });
  el.addEventListener("pointerup", () => (t.press = null));
  el.addEventListener("click", () => {
    if (t.dragged) return (t.dragged = false);
    if (t.e) clickTile(t.e);
  });
  folder.addEventListener("click", (ev) => {
    ev.stopPropagation();
    if (t.e) clickFolder(t.e);
  });
  cancel.addEventListener("click", (ev) => {
    ev.stopPropagation();
    if (!t.e) return;
    if (t.e.src === "firefox") browser.downloads.cancel(t.e.d.id).then(refresh, refresh);
    else jobAction(t.e, "kill").then(refresh, refresh);
  });
  tiles.set(key, t);
  return t;
}

function setIcon(t, src) {
  if (src && t.icon !== src) {
    t.parts.ic.src = src;
    t.icon = src;
  }
}

function setBar(bar, running, fraction) {
  bar.hidden = !running;
  if (!running) return;
  const known = fraction != null;
  bar.classList.toggle("unknown", !known);
  bar.firstChild.style.width = known ? `${Math.min(100, fraction * 100)}%` : "0";
}

function update(t, e) {
  t.e = e;
  const { ic, badge, name, sub, bar, folder, cancel } = t.parts;
  let label, desc;
  if (e.src === "firefox") {
    const d = e.d;
    label = baseName(d.filename);
    desc = describeFirefox(d);
    t.el.title = d.filename;
    t.el.classList.toggle("missing", d.state === "complete" && !d.exists);
    const running = d.state === "in_progress";
    setBar(bar, running && !(d.paused && !(d.totalBytes > 0)), d.totalBytes > 0 ? d.bytesReceived / d.totalBytes : d.paused ? 0 : null);
    cancel.hidden = !running;
    folder.classList.toggle("on", pending[d.id] === "show");
    folder.title = running ? (pending[d.id] === "show" ? "Don't show it in Yile when done" : "Show it in Yile when done") : "Show in Yile";
    badge.hidden = true;
    // Picture: the file's own (yarn-host), else Firefox's icon for its type.
    const pic = d.state === "complete" && d.exists ? pictures[d.filename] : null;
    setIcon(t, pic || typeIcons.get(d.id) || "");
    if (!pic && !typeIcons.has(d.id)) {
      typeIcons.set(d.id, "");
      browser.downloads.getFileIcon(d.id, { size: 32 }).then((url) => {
        typeIcons.set(d.id, url);
        if (tiles.get(e.key) === t && t.e) update(t, t.e);
      }, () => {});
    }
  } else {
    const j = e.j;
    label = jobName(e);
    desc = describeJob(e);
    t.el.title = jobFile(e) || j.dir || j.url;
    t.el.classList.remove("missing");
    const pct = /(\d+(?:\.\d+)?)\s*%/.exec(j.progress || "");
    setBar(bar, jobRunning(e), pct ? parseFloat(pct[1]) / 100 : null);
    cancel.hidden = !jobRunning(e);
    folder.classList.remove("on");
    folder.title = "Show in Yile";
    const pic = j.status === "done" ? pictures[jobFile(e)] : null;
    const own = `../icons/from-${e.src}.png`;
    setIcon(t, pic || own);
    badge.hidden = !pic;
    if (!badge.hidden && badge.getAttribute("src") !== own) badge.src = own;
  }
  if (name.textContent !== label) name.textContent = label;
  if (sub.textContent !== desc.text) sub.textContent = desc.text;
  sub.className = "sub" + (desc.cls ? " " + desc.cls : "");
}

// ---- actions ---------------------------------------------------------------------------------------------------------

async function viaHost(msg, fallback) {
  try {
    const reply = await host(msg);
    if (reply && reply.ok) return true;
    banner((reply && reply.error) || "That didn't work.");
    return false;
  } catch (_) {
    banner(HOST === "yarn_host_dev" ? "The test yarn-host isn't set up: run Yile's yarn-dev.bat. Using Firefox's own way for now." : "yarn-host isn't installed: run Yile's install.bat. Using Firefox's own way for now.");
    if (fallback) await fallback().catch(() => {});
    return false;
  }
}

// What dragging an entry carries: the finished file; a Niffler gallery of several files, its folder. Nothing while it
// is still downloading, failed, or the file is gone.
function dragPath(e) {
  if (e.src === "firefox") return e.d.state === "complete" && e.d.exists ? e.d.filename : null;
  if (e.j.status !== "done") return null;
  if (e.src === "niffler" && jobCount(e) > 1) return jobFolder(e) || null;
  return jobFile(e) || null;
}

// yarn-host opens a small Yile window under the mouse that carries on the drag (or stays as a tile to drag from).
// It takes the front, which closes this popup.
async function startDrag(path) {
  await viaHost({ type: "drag", paths: [path] });
}

// open / reveal / kill / clear, done by Reynard's or Niffler's own helper.
async function jobAction(e, action) {
  const r = await bg({ type: "job", src: e.src, action, id: e.j.id, file: e.fi });
  if (r && r.ok) return true;
  banner(`${SOURCES[e.src].name}: ${(r && r.error) || "that didn't work"}`);
  return false;
}

async function clickTile(e) {
  if (e.src !== "firefox") {
    const j = e.j;
    if (j.status === "error") return banner(j.error || "That download failed.");
    if (j.status !== "done") return;
    if (await jobAction(e, "open")) window.close();
    return;
  }
  const d = e.d;
  const id = d.id;
  if (d.state === "complete") {
    if (!d.exists) return;
    if (await viaHost({ type: "open", path: d.filename }, () => browser.downloads.open(id))) window.close();
  } else if (d.state === "interrupted") {
    if (d.canResume) await browser.downloads.resume(id).catch(() => {});
    else await browser.downloads.download({ url: d.url }).catch((err) => banner(String(err.message || err)));
    refresh();
  } else if (d.paused) {
    await browser.downloads.resume(id).catch(() => {});
    refresh();
  } else {
    await bg({ type: "whenDone", id, what: pending[id] === "open" ? null : "open" });
    refresh();
  }
}

async function clickFolder(e) {
  if (e.src !== "firefox") {
    if (await jobAction(e, "reveal")) window.close();
    return;
  }
  const d = e.d;
  if (d.state === "in_progress") {
    await bg({ type: "whenDone", id: d.id, what: pending[d.id] === "show" ? null : "show" });
    refresh();
    return;
  }
  if (await viaHost({ type: "show", path: d.filename }, () => browser.downloads.show(d.id))) window.close();
}

// Clears Firefox's list, and Reynard's / Niffler's finished ones when they're listed here (as their own Clear does).
$("#clear").addEventListener("click", async () => {
  await browser.downloads.erase({ state: "complete" }).catch(() => {});
  await browser.downloads.erase({ state: "interrupted" }).catch(() => {});
  for (const src of Object.keys(SOURCES)) {
    if (settings[src]) await bg({ type: "job", src, action: "clear" });
  }
  refresh();
});

$("#all").addEventListener("click", async () => {
  if (await viaHost({ type: "downloads_page" })) window.close();
});

// ---- settings (the gear) ---------------------------------------------------------------------------------------

$("#gear").appendChild(svg(GEAR));

function showSettings(on) {
  $("#settings").hidden = !on;
  $("#list").hidden = on;
  $("#gear").classList.toggle("on", on);
  if (on) {
    $("#empty").hidden = true;
    banner("");
    for (const src of Object.keys(SOURCES)) checkSource(src);
  } else {
    refresh();
  }
}

$("#gear").addEventListener("click", () => showSettings($("#settings").hidden));

// Which Reynard / Niffler answers (the version tells a test install from the everyday one), and how many it lists.
async function checkSource(src) {
  const note = $(`#n-${src}`);
  note.textContent = "checking…";
  note.className = "note";
  note.title = "";
  const r = await bg({ type: "source", src });
  if (r && r.ok) {
    note.textContent = `${r.test ? "test copy · " : ""}${r.version ? "v" + r.version + " · " : ""}${r.count} in its list`;
  } else {
    const err = (r && r.error) || "";
    note.textContent = /not found|no such native/i.test(err) ? "not installed" : "doesn't let Yarn in yet";
    note.title = err;
    note.className = "note bad";
  }
}

for (const src of Object.keys(SOURCES)) {
  $(`#s-${src}`).addEventListener("change", async (ev) => {
    settings[src] = ev.target.checked;
    await browser.storage.local.set({ [`show_${src}`]: settings[src] });
  });
}

async function loadSettings() {
  const s = await browser.storage.local.get(["show_reynard", "show_niffler"]);
  settings = { reynard: !!s.show_reynard, niffler: !!s.show_niffler };
  $("#s-reynard").checked = settings.reynard;
  $("#s-niffler").checked = settings.niffler;
}

// ---- refreshing --------------------------------------------------------------------------------------------------

async function refresh() {
  clearTimeout(timer);
  timer = null;
  if (!$("#settings").hidden) return;
  const firefox = (await browser.downloads.search({ orderBy: ["-startTime"], limit: LIMIT })).filter((d) => d.filename);
  pending = (await bg({ type: "pending" })) || {};
  let entries = firefox.map(fromFirefox);
  jobs = Object.values(settings).some(Boolean) ? (await bg({ type: "jobs" })) || {} : {};
  for (const [src, c] of Object.entries(jobs)) {
    entries = entries.concat(c.list.flatMap((j) => fromJobFiles(src, j, c.skew)));
  }
  entries.sort((a, b) => b.time - a.time);
  entries = entries.slice(0, LIMIT);

  const list = $("#list");
  const keep = new Set(entries.map((e) => e.key));
  for (const [key, t] of tiles) {
    if (!keep.has(key)) {
      t.el.remove();
      tiles.delete(key);
    }
  }
  entries.forEach((e, i) => {
    const t = tiles.get(e.key) || makeTile(e.key);
    update(t, e);
    if (list.children[i] !== t.el) list.insertBefore(t.el, list.children[i] || null);
  });
  $("#empty").hidden = entries.length > 0;
  $("#clear").disabled = !firefox.some((d) => d.state !== "in_progress") && !Object.values(jobs).some((c) => c.list.some((j) => !(j.status === "running" || j.status === "queued")));

  // Ask yarn-host for pictures of finished files it hasn't been asked about yet.
  const need = [];
  for (const e of entries) {
    if (e.src === "firefox" && e.d.state === "complete" && e.d.exists && !(e.d.filename in pictures)) {
      need.push({ path: e.d.filename, key: `${e.d.filename}|${e.d.fileSize}|${e.d.endTime || ""}` });
    } else if (e.src !== "firefox" && e.j.status === "done" && jobFile(e) && !(jobFile(e) in pictures)) {
      need.push({ path: jobFile(e), key: `${jobFile(e)}|${e.j.finished || ""}` });
    }
  }
  if (need.length) {
    for (const it of need) pictures[it.path] = null;
    Object.assign(pictures, (await bg({ type: "pictures", items: need })) || {});
    for (const e of entries) {
      const t = tiles.get(e.key);
      if (t && t.e) update(t, t.e);
    }
  }

  // Firefox doesn't announce progress, so look again while something is downloading.
  const busy = entries.some((e) => (e.src === "firefox" ? e.d.state === "in_progress" && !e.d.paused : jobRunning(e)));
  if (busy) timer = setTimeout(refresh, 500);
}

let soon = null;
function refreshSoon() {
  clearTimeout(soon);
  soon = setTimeout(refresh, 50);
}
browser.downloads.onCreated.addListener(refreshSoon);
browser.downloads.onChanged.addListener(refreshSoon);
browser.downloads.onErased.addListener(refreshSoon);

bg({ type: "seen" });
loadSettings().then(refresh, refresh);

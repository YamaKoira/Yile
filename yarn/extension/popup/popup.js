// Yarn's popup: the last 10 of Firefox's downloads, like Firefox's own panel but denser.
//
// Click a download: open it (still running: open it when it's done, click again to cancel that).
// Folder button: show it in Yile, selected (still running: show it when it's done).
// X: cancel a running download. Failed or cancelled: click to try again.

"use strict";

const LIMIT = 10;
const HOST = "yarn_host";
const $ = (sel) => document.querySelector(sel);
const host = (msg) => browser.runtime.sendNativeMessage(HOST, msg);
const bg = (msg) => browser.runtime.sendMessage(msg);

const tiles = new Map(); // download id -> { el, parts }
const speed = new Map(); // download id -> { bytes, time, rate }
const typeIcons = new Map(); // download id -> Firefox's icon for the file type
let pictures = {}; // path -> data URL from yarn-host (or null: none)
let pending = {}; // download id -> "open" | "show"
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

function site(d) {
  try {
    return new URL(d.referrer || d.url).hostname.replace(/^www\./, "");
  } catch (_) {
    return "";
  }
}

function when(iso) {
  if (!iso) return "";
  const t = new Date(iso);
  const today = new Date().toDateString() === t.toDateString();
  return today ? t.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : t.toLocaleDateString([], { day: "numeric", month: "short" });
}

function baseName(path) {
  return path.split(/[\\/]/).pop() || path;
}

function banner(text) {
  const b = $("#banner");
  b.textContent = text || "";
  b.hidden = !text;
}

// Time left for a running download, from its recent speed (or Firefox's own estimate before we have one).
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

// ---- what each download says ------------------------------------------------------------------------------------

function describe(d) {
  if (d.state === "complete") {
    if (!d.exists) return { text: "File moved or missing", cls: "" };
    return { text: [size(d.fileSize >= 0 ? d.fileSize : d.totalBytes), site(d), when(d.endTime)].filter(Boolean).join(" · "), cls: "" };
  }
  if (d.state === "interrupted") {
    const text = d.error === "USER_CANCELED" ? "Cancelled · click to try again" : "Failed · click to try again";
    return { text, cls: d.error === "USER_CANCELED" ? "" : "failed" };
  }
  // in progress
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

function makeTile(id) {
  const el = document.createElement("div");
  el.className = "tile";
  const ic = document.createElement("img");
  ic.className = "ic";
  ic.alt = "";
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
  el.append(ic, txt, folder, cancel);
  el.addEventListener("click", () => clickTile(id));
  folder.addEventListener("click", (e) => {
    e.stopPropagation();
    clickFolder(id);
  });
  cancel.addEventListener("click", (e) => {
    e.stopPropagation();
    browser.downloads.cancel(id).then(refresh, refresh);
  });
  const t = { el, parts: { ic, name, sub, bar, folder, cancel }, d: null, icon: "" };
  tiles.set(id, t);
  return t;
}

function update(t, d) {
  t.d = d;
  const { ic, name, sub, bar, folder, cancel } = t.parts;
  const file = baseName(d.filename);
  if (name.textContent !== file) name.textContent = file;
  t.el.title = d.filename;
  const { text, cls } = describe(d);
  if (sub.textContent !== text) sub.textContent = text;
  sub.className = "sub" + (cls ? " " + cls : "");
  t.el.classList.toggle("missing", d.state === "complete" && !d.exists);

  const running = d.state === "in_progress";
  bar.hidden = !running;
  if (running) {
    const known = d.totalBytes > 0;
    bar.classList.toggle("unknown", !known && !d.paused);
    bar.firstChild.style.width = known ? `${Math.min(100, (d.bytesReceived / d.totalBytes) * 100)}%` : "0";
  }
  cancel.hidden = !running;
  folder.classList.toggle("on", pending[d.id] === "show");
  folder.title = running ? (pending[d.id] === "show" ? "Don't show it in Yile when done" : "Show it in Yile when done") : "Show in Yile";

  // Picture: the file's own (yarn-host), else Firefox's icon for its type.
  const pic = d.state === "complete" && d.exists ? pictures[d.filename] : null;
  const src = pic || typeIcons.get(d.id) || "";
  if (src && t.icon !== src) {
    ic.src = src;
    t.icon = src;
  }
  if (!pic && !typeIcons.has(d.id)) {
    typeIcons.set(d.id, "");
    browser.downloads.getFileIcon(d.id, { size: 32 }).then((url) => {
      typeIcons.set(d.id, url);
      if (tiles.get(d.id) === t && t.d) update(t, t.d);
    }, () => {});
  }
}

// ---- actions ---------------------------------------------------------------------------------------------------------

async function viaHost(msg, fallback) {
  try {
    const reply = await host(msg);
    if (reply && reply.ok) return true;
    banner((reply && reply.error) || "That didn't work.");
    return false;
  } catch (_) {
    banner("yarn-host isn't installed: run Yile's install.bat. Using Firefox's own way for now.");
    if (fallback) await fallback().catch(() => {});
    return false;
  }
}

async function clickTile(id) {
  const t = tiles.get(id);
  const d = t && t.d;
  if (!d) return;
  if (d.state === "complete") {
    if (!d.exists) return;
    if (await viaHost({ type: "open", path: d.filename }, () => browser.downloads.open(id))) window.close();
  } else if (d.state === "interrupted") {
    if (d.canResume) await browser.downloads.resume(id).catch(() => {});
    else await browser.downloads.download({ url: d.url }).catch((e) => banner(String(e.message || e)));
    refresh();
  } else if (d.paused) {
    await browser.downloads.resume(id).catch(() => {});
    refresh();
  } else {
    const what = pending[id] === "open" ? null : "open";
    await bg({ type: "whenDone", id, what });
    refresh();
  }
}

async function clickFolder(id) {
  const t = tiles.get(id);
  const d = t && t.d;
  if (!d) return;
  if (d.state === "in_progress") {
    const what = pending[id] === "show" ? null : "show";
    await bg({ type: "whenDone", id, what });
    refresh();
    return;
  }
  if (await viaHost({ type: "show", path: d.filename }, () => browser.downloads.show(id))) window.close();
}

$("#clear").addEventListener("click", async () => {
  await browser.downloads.erase({ state: "complete" }).catch(() => {});
  await browser.downloads.erase({ state: "interrupted" }).catch(() => {});
  refresh();
});

$("#all").addEventListener("click", async () => {
  if (await viaHost({ type: "downloads_page" })) window.close();
});

// ---- refreshing --------------------------------------------------------------------------------------------------

async function refresh() {
  clearTimeout(timer);
  timer = null;
  const items = (await browser.downloads.search({ orderBy: ["-startTime"], limit: LIMIT })).filter((d) => d.filename);
  pending = (await bg({ type: "pending" })) || {};

  const list = $("#list");
  const keep = new Set(items.map((d) => d.id));
  for (const [id, t] of tiles) {
    if (!keep.has(id)) {
      t.el.remove();
      tiles.delete(id);
      speed.delete(id);
    }
  }
  items.forEach((d, i) => {
    const t = tiles.get(d.id) || makeTile(d.id);
    update(t, d);
    if (list.children[i] !== t.el) list.insertBefore(t.el, list.children[i] || null);
  });
  $("#empty").hidden = items.length > 0;
  $("#clear").disabled = !items.some((d) => d.state !== "in_progress");

  // Ask yarn-host for pictures of finished files it hasn't been asked about yet.
  const need = items.filter((d) => d.state === "complete" && d.exists && !(d.filename in pictures));
  if (need.length) {
    for (const d of need) pictures[d.filename] = null;
    const got = await bg({ type: "pictures", items: need.map((d) => ({ path: d.filename, key: `${d.filename}|${d.fileSize}|${d.endTime || ""}` })) });
    Object.assign(pictures, got || {});
    for (const d of need) {
      const t = tiles.get(d.id);
      if (t && t.d) update(t, t.d);
    }
  }

  // Firefox doesn't announce progress, so look again while something is downloading.
  if (items.some((d) => d.state === "in_progress" && !d.paused)) timer = setTimeout(refresh, 500);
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
refresh();

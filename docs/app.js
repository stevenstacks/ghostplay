// Download page: picks the right installer for this computer and shows the changelog.
// All text from outside goes in with textContent only (never innerHTML).

const REPO = "stevenstacks/ghostplay";
// The newest published release (drafts are not returned), shared by both parts below.
const latest = fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers: { Accept: "application/vnd.github+json" } })
  .then(r => (r.ok ? r.json() : null)).catch(() => null);

(async () => {
  const ua = navigator.userAgent;
  const os = /Mac/i.test(navigator.platform || ua) && !/iPhone|iPad/i.test(ua) ? "mac" : /Win/i.test(navigator.platform || ua) ? "win" : null;
  const cta = document.getElementById("cta"), ctaText = document.getElementById("ctaText"), meta = document.getElementById("meta");
  if (os) document.getElementById(os).classList.add("mine");

  const rel = await latest;
  // Only download links from this repo's releases are used.
  const okUrl = u => typeof u === "string" && u.startsWith(`https://github.com/${REPO}/releases/download/`);
  const assets = (rel?.assets || []).filter(a => okUrl(a.browser_download_url));
  const find = re => assets.find(a => re.test(a.name));
  const exe = find(/x64-setup\.exe$/i), msi = find(/\.msi$/i), dmg = find(/\.dmg$/i);
  const set = (id, a) => { if (a) document.getElementById(id).href = a.browser_download_url; };
  set("winExe", exe); set("winMsi", msi); set("macDmg", dmg);

  if (!rel || !assets.length) {
    // No published release yet: no links to GitHub, only a clear "coming soon".
    meta.textContent = "The first release is coming soon.";
    for (const id of ["cta", "winExe", "winMsi", "macDmg"]) {
      const el = document.getElementById(id);
      el.removeAttribute("href"); el.classList.add("soon"); el.setAttribute("aria-disabled", "true");
    }
    ctaText.textContent = "Coming soon";
    return;
  }
  const mb = a => (a.size / 1048576).toFixed(1) + " MB";
  const version = rel.tag_name, date = new Date(rel.published_at).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
  const mine = os === "mac" ? dmg : os === "win" ? exe : null;
  if (mine) {
    cta.href = mine.browser_download_url;
    ctaText.textContent = os === "mac" ? "Download for Mac" : "Download for Windows";
    meta.textContent = `${version} · ${mb(mine)} · ${date}`;
  } else {
    meta.textContent = `${version} · ${date}`;
  }
})();

// "What's new": docs/updates.json, newest first. Simple words, one line per change.
(async () => {
  const box = document.getElementById("log");
  let list = [];
  try { const r = await fetch("updates.json", { cache: "no-cache" }); if (r.ok) list = await r.json(); } catch { }
  if (!Array.isArray(list) || !list.length) return;
  // Hide versions that are not published yet (newer than the latest release).
  const num = v => String(v).replace(/^v/, "").split(".").map(n => parseInt(n, 10) || 0);
  const newer = (a, b) => { const x = num(a), y = num(b); for (let i = 0; i < 3; i++) if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) > (y[i] || 0); return false; };
  const rel = await latest;
  if (rel?.tag_name) list = list.filter(r => !newer(r.version, rel.tag_name));
  const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
  box.textContent = "";
  list.forEach((r, i) => {
    const card = el("article", "rel" + (i === 0 ? " newest" : ""));
    const head = el("div", "head");
    head.append(el("span", "ver", "v" + r.version), el("span", "title", r.title || ""));
    const d = new Date(r.date + "T12:00:00");
    if (!isNaN(d)) head.append(el("span", "date", d.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" })));
    const ul = el("ul");
    for (const item of r.items || []) ul.append(el("li", null, item));
    card.append(head, ul); box.append(card);
  });
})();

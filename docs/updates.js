// What's new page: the list from updates.json, newest first. Versions that are not published
// yet (newer than the latest GitHub release) stay hidden. Text goes in with textContent only.
const REPO = "stevenstacks/ghostplay";
const latest = fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers: { Accept: "application/vnd.github+json" } })
  .then(r => (r.ok ? r.json() : null)).catch(() => null);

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

// Download page: picks the right installer for this computer.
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

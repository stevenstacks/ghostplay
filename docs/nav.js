// Navbar: glass look after a small scroll, and on the main page the link of the section in view turns green.
(() => {
  const nav = document.querySelector(".topnav");
  const onScroll = () => nav.classList.toggle("scrolled", window.scrollY > 20);
  window.addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  const links = [...nav.querySelectorAll('.links a[href^="#"]')];
  const sections = links.map(a => document.querySelector(a.getAttribute("href"))).filter(Boolean);
  if (!sections.length || !("IntersectionObserver" in window)) return;
  const io = new IntersectionObserver(entries => {
    for (const e of entries) {
      if (!e.isIntersecting) continue;
      for (const a of links) a.classList.toggle("on", a.getAttribute("href") === "#" + e.target.id);
    }
  }, { rootMargin: "-40% 0px -55% 0px" });
  sections.forEach(s => io.observe(s));
  window.addEventListener("scroll", () => { if (window.scrollY < 200) links.forEach(a => a.classList.remove("on")); }, { passive: true });
})();

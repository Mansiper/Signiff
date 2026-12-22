// Theme toggle, copy buttons and direct download links.
// Without JavaScript the page still works: the download buttons open the releases page.
(() => {
  "use strict";

  const RELEASES_REPO = "Mansiper/Signiff"; // must be public; also used in index.html links
  const root = document.documentElement;
  const theme = () => root.getAttribute("data-bs-theme");

  /* ---------- Theme ---------- */

  const toggle = document.getElementById("theme-toggle");

  function setTheme(value) {
    root.setAttribute("data-bs-theme", value);
    labelToggle();
  }
  function labelToggle() {
    toggle.setAttribute("aria-label", `Switch to ${theme() === "dark" ? "light" : "dark"} theme`);
  }
  labelToggle();

  toggle.addEventListener("click", () => {
    const next = theme() === "dark" ? "light" : "dark";
    try { localStorage.setItem("theme", next); } catch { /* private mode: only for this visit */ }
    setTheme(next);
  });

  // Follows the system until the visitor picks a theme.
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", (e) => {
    let saved = null;
    try { saved = localStorage.getItem("theme"); } catch { /* same as not saved */ }
    if (!saved) setTheme(e.matches ? "dark" : "light");
  });

  /* ---------- Mobile menu closes after a jump ---------- */

  const nav = document.getElementById("nav");
  nav.addEventListener("click", (e) => {
    if (e.target.closest("a") && nav.classList.contains("show")) bootstrap.Collapse.getOrCreateInstance(nav).hide();
  });

  /* ---------- Folded changes in the demo ---------- */

  for (const fold of document.querySelectorAll(".fold")) {
    fold.addEventListener("click", () => {
      fold.setAttribute("aria-expanded", String(fold.getAttribute("aria-expanded") !== "true"));
    });
  }

  /* ---------- Copy buttons ---------- */

  const icon = (name) => `<svg class="icon" aria-hidden="true"><use href="#i-${name}"/></svg>`;

  for (const box of document.querySelectorAll(".cmd")) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "copy";
    button.setAttribute("aria-label", "Copy");
    button.innerHTML = icon("copy");
    button.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(box.querySelector("pre").textContent);
      } catch {
        return; // no clipboard access: the text can still be selected
      }
      button.innerHTML = icon("check2");
      button.setAttribute("aria-label", "Copied");
      setTimeout(() => {
        button.innerHTML = icon("copy");
        button.setAttribute("aria-label", "Copy");
      }, 1600);
    });
    box.append(button);
  }

  /* ---------- Downloads ---------- */

  const ua = navigator.userAgent;
  const mobile = /Android|iPhone|iPad/.test(ua) || (/Mac/.test(ua) && navigator.maxTouchPoints > 1);
  const os = mobile ? null : /Windows/.test(ua) ? "windows" : /Mac/.test(ua) ? "macos" : /Linux/.test(ua) ? "linux" : null;
  const platform = os && document.querySelector(`.platform[data-os="${os}"]`);
  const heroButton = document.getElementById("hero-download");

  if (platform) {
    platform.classList.add("mine");
    const name = platform.querySelector("h3").textContent.trim();
    heroButton.querySelector("span").textContent = `Download for ${name}`;
  }

  async function latestRelease() {
    const key = "signiff-release";
    try {
      const cached = JSON.parse(sessionStorage.getItem(key));
      if (cached) return cached;
    } catch { /* no usable cache */ }
    const response = await fetch(`https://api.github.com/repos/${RELEASES_REPO}/releases/latest`);
    if (response.status === 404) return null;
    if (!response.ok) throw new Error(`GitHub answered ${response.status}`);
    const { tag_name, published_at, assets } = await response.json();
    const release = { tag_name, published_at, assets: assets.map((a) => ({ name: a.name, url: a.browser_download_url, size: a.size })) };
    try { sessionStorage.setItem(key, JSON.stringify(release)); } catch { /* not cached */ }
    return release;
  }

  latestRelease().then((release) => {
    const info = document.getElementById("release-info");
    if (!release) {
      info.textContent = "The first public build is on its way. It will appear here and on the releases page.";
      return;
    }
    for (const link of document.querySelectorAll("[data-asset]")) {
      const asset = release.assets.find((a) => new RegExp(link.dataset.asset).test(a.name));
      if (!asset) continue;
      link.href = asset.url;
      link.title = `${asset.name}, ${(asset.size / 1048576).toFixed(1)} MB`;
    }
    const date = new Date(release.published_at).toLocaleDateString("en", { dateStyle: "long" });
    info.textContent = `Version ${release.tag_name.replace(/^v/, "")}, released ${date}. Free, and it keeps itself up to date.`;
    const main = platform?.querySelector(".btn[data-asset]");
    if (main?.title) heroButton.href = main.href;
  }).catch(() => { /* offline or rate limited: the links keep opening the releases page */ });
})();

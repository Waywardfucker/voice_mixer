(() => {
  const releaseLabel = document.getElementById("release-version-label");
  const releaseLink = document.getElementById("release-version");
  const cacheKey = "voice-mixer-latest-release";
  const maxCacheAge = 30 * 60 * 1000;

  function formatRelease(release) {
    const tag = String(release.tag_name || "").replace(/^v/i, "");
    const published = new Date(release.published_at);
    const date = Number.isNaN(published.getTime())
      ? ""
      : ` · ${published.toLocaleDateString("ru-RU", { day: "2-digit", month: "2-digit", year: "numeric" })}`;
    return tag ? `v${tag}${date}` : "Открыть последний релиз";
  }

  function applyRelease(release) {
    if (!releaseLabel || !releaseLink) return;
    releaseLabel.textContent = formatRelease(release);
    if (typeof release.html_url === "string" && release.html_url.startsWith("https://github.com/")) {
      releaseLink.href = release.html_url;
    }
    releaseLink.classList.add("is-loaded");
  }

  async function loadLatestRelease() {
    if (!releaseLabel) return;
    try {
      const cached = JSON.parse(sessionStorage.getItem(cacheKey) || "null");
      if (cached && Date.now() - cached.savedAt < maxCacheAge && cached.release) {
        applyRelease(cached.release);
        return;
      }
    } catch { /* private mode or malformed cache */ }

    const controller = new AbortController();
    const timer = window.setTimeout(() => controller.abort(), 7000);
    try {
      const response = await fetch("https://api.github.com/repos/Waywardfucker/voice_mixer/releases/latest", {
        headers: { Accept: "application/vnd.github+json" },
        signal: controller.signal,
      });
      if (!response.ok) return;
      const release = await response.json();
      applyRelease(release);
      try {
        sessionStorage.setItem(cacheKey, JSON.stringify({ savedAt: Date.now(), release }));
      } catch { /* storage is optional */ }
    } catch { /* the static link remains usable when GitHub is unavailable */ }
    finally { window.clearTimeout(timer); }
  }

  function enableReveal() {
    if (!("IntersectionObserver" in window) || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const targets = [...document.querySelectorAll(".steps li, .platform-guide, .qr-item, .product-shot")];
    for (const target of targets) target.classList.add("reveal");
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (entry.isIntersecting) {
          entry.target.classList.add("revealed");
          observer.unobserve(entry.target);
        }
      }
    }, { rootMargin: "0px 0px -8% 0px", threshold: 0.08 });
    for (const target of targets) observer.observe(target);
    window.setTimeout(() => {
      for (const target of targets) target.classList.add("revealed");
    }, 1400);
  }

  loadLatestRelease();
  enableReveal();
})();

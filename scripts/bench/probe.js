// Spike probe: records requestAnimationFrame intervals for 10 s after load, then shows the
// summary in the page and in the window title. It makes no requests and writes no files.
(() => {
  const DURATION_MS = 10000;
  const intervals = [];
  let last = null;
  let start = null;
  const tick = (now) => {
    if (start === null) start = now;
    if (last !== null) intervals.push(now - last);
    last = now;
    if (now - start < DURATION_MS) {
      requestAnimationFrame(tick);
      return;
    }
    const sorted = intervals.slice().sort((a, b) => a - b);
    const pick = (q) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))] ?? null;
    const summary = {
      frames: intervals.length,
      medianMs: pick(0.5),
      p95Ms: pick(0.95),
      maxMs: sorted.length ? sorted[sorted.length - 1] : null,
      over25ms: intervals.filter((x) => x > 25).length,
    };
    const text = "rAF probe " + JSON.stringify(summary);
    document.title = text;
    const box = document.createElement("pre");
    box.id = "bench-probe";
    box.textContent = text;
    box.style.cssText =
      "position:fixed;left:0;bottom:0;margin:0;padding:8px;z-index:99999;background:#000;color:#0f0;font:14px monospace";
    document.body.appendChild(box);
  };
  addEventListener("load", () => requestAnimationFrame(tick));
})();

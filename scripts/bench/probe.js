// Native window benchmark probe. native-run.sh copies this file into the built frontend (the
// app has no hook for it), and the page runs it on load. It drives the UI by DOM events only,
// makes no requests and writes no files. Results leave the page the way any message does: the
// probe types "HEARTH_BENCH <json>" into the composer of the seeded "bench results" thread and
// sends it, and the app stores it in its database, which native-run.sh reads from outside. Each
// message is a JSON object with a "phase":
//   core    cold_wall_ms (wall-clock epoch ms of the first stable paint of the seeded sidebar),
//           open_thread_ms, diff_ms
//   idle5   five threads opened and five seconds idle (the script samples memory now)
//   done    scroll, keystroke and stream numbers
//   error   what went wrong
// The seeded data comes from crates/core/examples/bench_seed.rs (titles below).
(() => {
  const MARK = "HEARTH_BENCH ";
  const LONG = "bench long 2000";
  const WORKTREE = "bench worktree";
  const RESULTS = "bench results";
  const PLAIN = [1, 2, 3, 4, 5].map((n) => `bench plain ${n}`);
  const LAST_TEXT = "request number 999";
  const STREAM_TIMEOUT_MS = 100000;

  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const raf = () => new Promise((r) => requestAnimationFrame(r));
  const raf2 = async () => { await raf(); await raf(); };
  const fail = (what) => { throw new Error(what); };
  let resultsIndex = -1; // position of the results thread in the sidebar (its title changes once used)

  async function waitFor(what, test, ms = 20000) {
    const start = performance.now();
    for (;;) {
      const v = test();
      if (v) return v;
      if (performance.now() - start > ms) fail("timed out waiting for " + what);
      await raf();
    }
  }

  const q = (sel, root = document) => root.querySelector(sel);
  const qa = (sel, root = document) => [...root.querySelectorAll(sel)];
  const threadButton = (title) =>
    qa(".sb-scroll .thread").find((b) => q(".t-title", b)?.textContent === title);
  const buttonByText = (text, root = document) =>
    qa("button", root).find((b) => b.textContent.trim() === text);
  const activeTitle = () => q(".th-title")?.textContent;

  async function openThread(title, done) {
    const b = await waitFor("thread " + title, () => threadButton(title));
    const t0 = performance.now();
    b.click();
    await waitFor("thread " + title + " content", () => activeTitle() === title && done());
    await raf2();
    return performance.now() - t0;
  }

  const rowsText = () => qa(".transcript .row").map((r) => r.textContent).join("\n");
  const longLoaded = () => rowsText().includes(LAST_TEXT);

  function setText(el, value) {
    const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set;
    set.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }

  const pick = (sorted, qn) =>
    sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(qn * sorted.length) - 1))];

  async function frames(ms, perFrame) {
    const intervals = [];
    let last = null;
    const start = performance.now();
    await new Promise((resolve) => {
      const tick = (now) => {
        if (last !== null) intervals.push(now - last);
        last = now;
        perFrame(now - start);
        if (now - start < ms) requestAnimationFrame(tick);
        else resolve();
      };
      requestAnimationFrame(tick);
    });
    return intervals;
  }

  async function publish(obj) {
    const buttons = qa(".sb-scroll .thread");
    if (resultsIndex < 0) resultsIndex = buttons.findIndex((b) => q(".t-title", b)?.textContent === RESULTS);
    if (resultsIndex < 0) fail("no results thread");
    buttons[resultsIndex].click();
    const box = await waitFor("results composer", () => {
      const t = q('textarea[aria-label="Message"]');
      return t && !t.disabled ? t : null;
    });
    setText(box, MARK + JSON.stringify(obj));
    await raf();
    const send = await waitFor("Send", () => {
      const b = buttonByText("Send");
      return b && !b.disabled ? b : null;
    });
    send.click();
    await waitFor("send accepted", () => !buttonByText("Send") || q('textarea[aria-label="Message"]').value === "");
    await raf2();
  }

  async function core() {
    // Cold start: the sidebar lists every seeded thread and has stayed put for two frames.
    await waitFor("seeded sidebar", () => qa(".sb-scroll .thread").length >= 8, 60000);
    await raf2();
    const cold_wall_ms = performance.timeOrigin + performance.now();

    const open_thread_ms = await openThread(LONG, longLoaded);
    if (qa(".transcript .row").length === 0) fail("the 2,000-turn transcript has no rows");

    await openThread(WORKTREE, () => true);
    const changes = qa(".th-actions button").find((b) => q(".lbl", b)?.textContent === "Changes");
    (changes ?? fail("no Changes button")).click();
    const whole = await waitFor("Whole worktree", () => buttonByText("Whole worktree"));
    const t0 = performance.now();
    whole.click();
    await waitFor("diff rows", () => qa(".diff-row").length > 0, 30000);
    await raf2();
    const diff_ms = performance.now() - t0;
    if (!q(".files")?.textContent.includes("big.txt")) fail("the worktree change is not big.txt");
    const sizer = q(".diff-scroll > div");
    if (!sizer || parseFloat(sizer.style.height) < 5000) fail("the diff does not have 5,000 rows");
    await publish({ phase: "core", cold_wall_ms, open_thread_ms, diff_ms });
  }

  async function idle() {
    for (const title of PLAIN) await openThread(title, () => true);
    await sleep(5000);
    await publish({ phase: "idle5" });
    await sleep(12000); // the script takes three footprint samples, 2 s apart, inside this window
  }

  async function scroll() {
    await openThread(LONG, longLoaded);
    const el = q(".transcript");
    const range = el.scrollHeight - el.clientHeight;
    if (range < 100000) fail("the transcript is too short to scroll: " + range);
    const intervals = await frames(5000, (t) => {
      el.scrollTop = range - ((t * 4) % range); // 4,000 px per second, upwards
    });
    const sorted = intervals.slice().sort((a, b) => a - b);
    const median = pick(sorted, 0.5);
    // The raw intervals go along so native-collect.mjs can score them by whole refresh periods.
    return {
      frames: intervals.length,
      fps_p5: 1000 / pick(sorted, 0.95),
      p95_ms: pick(sorted, 0.95),
      median_ms: median,
      late: intervals.filter((x) => x > 1.5 * median).length,
      intervals: intervals.map((x) => Math.round(x * 100) / 100),
    };
  }

  async function keystrokes() {
    const box = q('textarea[aria-label="Message"]') ?? fail("no composer");
    const samples = [];
    for (let i = 0; i < 40; i++) {
      const t0 = performance.now();
      setText(box, box.value + "x");
      await raf();
      samples.push(performance.now() - t0);
      await sleep(40);
    }
    setText(box, "");
    await raf();
    const sorted = samples.slice().sort((a, b) => a - b);
    return { n: samples.length, median_ms: pick(sorted, 0.5), p95_ms: pick(sorted, 0.95) };
  }

  async function stream() {
    await openThread(PLAIN[0], () => true);
    const box = q('textarea[aria-label="Message"]') ?? fail("no composer");
    setText(box, "stream please");
    await raf();
    const send = await waitFor("Send", () => {
      const b = buttonByText("Send");
      return b && !b.disabled ? b : null;
    });
    send.click();
    await waitFor("stream to start", () => buttonByText("Stop"));
    const intervals = [];
    let last = null;
    const start = performance.now();
    await new Promise((resolve) => {
      const tick = (now) => {
        if (last !== null) intervals.push(now - last);
        last = now;
        if (!buttonByText("Stop")) resolve();
        else if (now - start > STREAM_TIMEOUT_MS) fail("the stream did not finish");
        else requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    });
    if (!rowsText().includes("tok")) fail("no streamed text in the transcript");
    const sorted = intervals.slice().sort((a, b) => a - b);
    const median = pick(sorted, 0.5);
    return {
      frames: intervals.length,
      seconds: (performance.now() - start) / 1000,
      median_ms: median,
      late: intervals.filter((x) => x > 1.5 * median).length,
    };
  }

  async function main() {
    try {
      await core();
      await idle();
      const scrolled = await scroll();
      const key = await keystrokes();
      const streamed = await stream();
      await publish({ phase: "done", scroll: scrolled, key, stream: streamed });
    } catch (e) {
      await publish({ phase: "error", message: String(e && e.message ? e.message : e) });
    }
  }
  main();
})();

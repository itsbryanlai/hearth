/* Hearth redesign prototype. Everything here is simulated: no agent, git or gh is invoked. */
(function () {
  const HD = window.HD;
  const $ = (s) => document.querySelector(s);
  const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  const P = {
    chev: "M9 6l6 6-6 6", plus: "M12 5v14M5 12h14", branch: "M6 3v12M18 9a3 3 0 100-6 3 3 0 000 6zM6 21a3 3 0 100-6 3 3 0 000 6zM18 9a9 9 0 01-9 9",
    x: "M6 6l12 12M18 6L6 18", up: "M12 19V5M5 12l7-7 7 7", more: "M5 12h.01M12 12h.01M19 12h.01", check: "M5 12l5 5L20 7", down: "M6 9l6 6 6-6",
    swap: "M7 4L3 8l4 4M3 8h14M17 20l4-4-4-4M21 16H7", archive: "M3 5h18v4H3zM5 9v10h14V9M10 13h4", diff: "M12 3v10M7 8h10M7 20h10",
    spark: "M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8z", tool: "M14.7 6.3a4 4 0 00-5 5L3 18l3 3 6.7-6.7a4 4 0 005-5l-2.4 2.4-2.6-.6-.6-2.6z",
    pen: "M4 20h4L19 9l-4-4L4 16z", term: "M4 17l6-5-6-5M12 19h8", alert: "M12 9v4M12 17h.01M10.3 3.9L2.4 18a2 2 0 001.7 3h15.8a2 2 0 001.7-3L13.7 3.9a2 2 0 00-3.4 0z",
    bars: "M5 20V10M12 20V4M19 20v-7", ship: "M5 12h14M13 6l6 6-6 6", folder: "M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v8a2 2 0 01-2 2H5a2 2 0 01-2-2z", trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13",
  };
  const ic = (n, cls = "") => (n === "more" ? '<svg class="i fill" viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>'
    : n === "stop" ?'<svg class="i fill" viewBox="0 0 24 24" aria-hidden="true"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>'
    : `<svg class="i ${cls}" viewBox="0 0 24 24" aria-hidden="true"><path d="${P[n]}"/></svg>`);

  const S = { active: "t1", showArch: false, panel: null, scope: "turn", turnId: "turn2", fileId: null, split: false, menu: null, dialog: null,
    open: {}, drafts: {}, toast: "", ship: {}, stick: true };
  const timers = {};
  const T = (id) => HD.threads.find((t) => t.id === id);
  const agent = (id) => HD.agents.find((a) => a.id === id);
  const model = (t) => agent(t.agent).models.find((m) => m.id === t.model)?.label ?? t.model;
  const proj = (id) => HD.projects.find((p) => p.id === id);
  const cur = () => T(S.active);
  const hasDiff = (t) => t && t.branch === "hearth/fix-flaky-auth";
  const shipOf = (t) => (S.ship[t.id] ??= { msg: "fix(auth): inject a clock so the session expiry test is deterministic", commit: null, reviewed: false, pushed: false, pr: false, busy: false,
    title: "Fix flaky auth test by injecting a clock", body: "## What\nInject a `Clock` into `SessionStore` so the expiry test no longer sleeps.\n\n## Why\nThe test raced real time and failed about one run in ten on CI.\n\n## Verified\nThe auth suite passes, including 200 looped runs with no failures." });
  const statusText = (t) => (t.archived ? "Archived" : t.status === "running" ? "Working…" : t.status === "approval" ? "Needs your approval" : "Idle");
  const slug = (s) => s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 28) || "thread";
  const fmt = (n) => (n >= 1e6 ? (n / 1e6).toFixed(1) + "M" : n >= 1e3 ? Math.round(n / 1e3) + "k" : String(n));

  function toast(msg) { S.toast = msg; renderLayer(); clearTimeout(toast.t); toast.t = setTimeout(() => { S.toast = ""; renderLayer(); }, 2600); }

  /* ---------- Sidebar ---------- */
  function renderSidebar() {
    const list = (pid) => {
      const all = HD.threads.filter((t) => t.project === pid && (S.showArch || !t.archived));
      const ids = new Set(all.map((t) => t.id));
      const top = all.filter((t) => !(t.parent && ids.has(t.parent)));
      return top.flatMap((t) => [t, ...all.filter((c) => c.parent === t.id && ids.has(t.id))]);
    };
    $("#sidebar").innerHTML = `
      <div class="sb-top"><div class="lights" aria-hidden="true"><i></i><i></i><i></i></div><span class="brand">Hearth</span></div>
      <div class="sb-actions"><button class="btn" data-act="newthread" data-od-id="new-thread">${ic("plus")} New thread</button></div>
      <div class="sb-scroll">${HD.projects.map((p) => {
        const items = list(p.id);
        return `<section data-od-id="project-${p.id}"><div class="proj-head">
          <button class="proj-toggle" data-act="toggleproj" data-arg="${p.id}" aria-expanded="${p.open}" title="${esc(p.path)}">${ic("chev")}<span class="proj-name">${esc(p.name)}</span></button>
          <button class="btn ghost icon sm proj-add" data-act="newthread" data-arg="${p.id}" aria-label="New thread in ${esc(p.name)}">${ic("plus")}</button></div>
          ${p.open ? `<ul class="threads">${items.length ? items.map((t) => `<li><button class="thread${t.parent ? " child" : ""}${t.archived ? " archived" : ""}" data-act="select" data-arg="${t.id}" aria-current="${t.id === S.active}">
            <span class="dot s-${t.status}" aria-hidden="true"></span>
            <span><span class="t-title">${esc(t.title)}</span><span class="t-meta"><span class="glyph ${t.agent === "qwen" ? "q" : ""}" style="width:14px;height:14px;font-size:9px">${agent(t.agent).glyph}</span>${t.branch ? esc(t.branch.replace("hearth/", "")) : "in repo"}${t.status === "approval" ? ' · <span style="color:var(--warn)">needs approval</span>' : t.status === "running" ? " · working" : t.archived ? " · archived" : ""}</span></span></button></li>`).join("") : '<li class="sb-empty">No threads yet</li>'}</ul>` : ""}</section>`; }).join("")}</div>
      <div class="sb-foot"><button class="btn ghost sm" data-act="usage">${ic("bars")} Usage</button>
        <button class="btn ghost sm" data-act="togglearch" aria-pressed="${S.showArch}">${ic("archive")} ${S.showArch ? "Hide" : "Show"} archived</button><span class="grow"></span>
        <button class="btn ghost icon sm" data-act="addproject" aria-label="Add project" title="Add project">${ic("folder")}</button></div>`;
  }

  /* ---------- Header ---------- */
  function renderHead() {
    const t = cur();
    if (!t) { $("#head").innerHTML = `<div class="th-id"><h1 class="th-title">No thread selected</h1></div>`; return; }
    const busy = t.status === "running" || t.status === "approval" || t.archived;
    const others = HD.agents.filter((a) => a.id !== t.agent);
    $("#head").innerHTML = `
      <div class="th-id"><h1 class="th-title" data-od-id="thread-title">${esc(t.title)}</h1>
        <div class="th-meta"><span>${esc(proj(t.project).name)}</span>
          ${t.branch ? `<span class="chip">${ic("branch")} <span class="mono">${esc(t.branch)}</span></span><span>from ${esc(t.base)}</span>` : "<span>working in repo</span>"}
          <span style="color:${t.status === "approval" ? "var(--warn)" : "inherit"}">${statusText(t)}</span></div></div>
      <div class="th-actions">
        <div class="model"><button class="btn" data-act="menu" data-arg="model" aria-haspopup="menu" aria-expanded="${S.menu === "model"}" data-od-id="model-picker"><span class="glyph ${t.agent === "qwen" ? "q" : ""}">${agent(t.agent).glyph}</span>${esc(agent(t.agent).label)} · ${esc(model(t))} ${ic("down")}</button>
          ${S.menu === "model" ? `<div class="pop" role="menu"><h4>Model</h4>${agent(t.agent).models.map((m) => `<button role="menuitemradio" aria-checked="${m.id === t.model}" data-act="setmodel" data-arg="${m.id}" ${busy ? "disabled" : ""}>${esc(m.label)}<span class="check">${ic("check")}</span></button>`).join("")}
          ${busy && !t.archived ? '<p class="muted" style="margin:4px 8px 6px;font-size:12px">Models can change between turns.</p>' : ""}
          ${others.length ? `<hr><button role="menuitem" data-act="handoff" ${busy ? "disabled" : ""}>${ic("swap")} Hand off to ${esc(others[0].label)}…</button>` : ""}</div>` : ""}</div>
        <button class="btn" data-act="panel" data-arg="changes" aria-pressed="${S.panel === "changes"}" data-od-id="open-changes">${ic("diff")}<span class="lbl">Changes</span>${t.stat.a + t.stat.d ? `<span class="stat"><span class="a">+${t.stat.a}</span> <span class="d">−${t.stat.d}</span></span>` : ""}</button>
        <button class="btn strong" data-act="panel" data-arg="ship" ${busy ? "disabled" : ""} data-od-id="open-ship">${ic("ship")}<span class="lbl">Ship</span></button>
        <div class="model"><button class="btn icon" data-act="menu" data-arg="more" aria-label="More actions" aria-haspopup="menu" aria-expanded="${S.menu === "more"}">${ic("more")}</button>
          ${S.menu === "more" ? `<div class="pop" role="menu">
            <button role="menuitem" data-act="handoff" ${busy || !others.length ? "disabled" : ""}>${ic("swap")} Hand off…</button>
            <button role="menuitem" data-act="archive" ${t.status === "running" ? "disabled" : ""}>${ic("archive")} ${t.archived ? "Restore thread" : "Archive thread"}</button>
            ${t.archived && t.branch ? `<hr><button role="menuitem" data-act="cleanup">${ic("trash")} Worktree cleanup…</button>` : ""}</div>` : ""}</div>
      </div>`;
  }

  function renderBanners() {
    const t = cur();
    $("#banners").innerHTML = t && t.archived ? `<div class="banner" role="status">${ic("archive")}<span>This thread is archived. Restore it to send a message.</span><button class="btn sm" data-act="archive">Restore</button></div>` : "";
  }

  /* ---------- Transcript ---------- */
  const isAct = (b) => ["reasoning", "tool", "fileEdit", "command"].includes(b.kind);
  const md = (s) => esc(s).replace(/`([^`]+)`/g, "<code>$1</code>");
  function actHtml(b) {
    const open = !!S.open[b.id];
    const exp = (icon, label, tag, body) => `<div class="act"><button class="act-row" data-act="toggle" data-arg="${b.id}" aria-expanded="${open}">${ic(icon)}<span class="lbl">${label}</span>${tag}${ic("chev", "chev")}</button>${open ? `<div class="act-body">${body}</div>` : ""}</div>`;
    if (b.kind === "reasoning") return exp("spark", "Reasoning", "", `<div class="think">${esc(b.text)}</div>`);
    if (b.kind === "tool") return exp("tool", esc(b.title), `<span class="tag ${b.status === "failed" ? "failed" : b.status === "running" ? "run" : ""}">${b.status}</span>`, `<pre>${esc(b.output || "(no output)")}</pre>`);
    if (b.kind === "command") return `<div class="act"><div class="act-row">${ic("term")}<span class="lbl mono">$ ${esc(b.command)}</span>${b.exitCode !== undefined ? `<span class="tag ${b.exitCode ? "failed" : ""}">exit ${b.exitCode}</span>` : ""}</div></div>`;
    const key = { "src/auth/clock.ts": "clock", "src/auth/session.ts": "session", "src/auth/session.test.ts": "test" }[b.path];
    return `<div class="act"><button class="act-row" ${key ? `data-act="openfile" data-arg="${key}"` : "disabled"} title="${key ? "Show in Changes" : ""}">${ic("pen")}<span class="lbl mono">${esc(b.path)}</span><span class="tag">${b.editKind}</span></button></div>`;
  }
  function approvalHtml(b, t) {
    const r = b.request;
    if (b.answer) return `<div class="approval done"><div class="eyebrow">${ic("check")} Answered · ${esc(r.tool)} · ${{ allowOnce: "Allowed once", allowForThread: "Allowed for this thread", deny: "Denied" }[b.answer]}</div><p class="q" style="margin:0;font-size:14px">${esc(r.title)}</p></div>`;
    const remember = agent(t.agent).remembersApprovals && r.tool !== "hearth.handoff";
    return `<div class="approval" role="group" aria-label="Approval: ${esc(r.title)}" data-od-id="approval-card"><div class="eyebrow"><span class="dot s-approval" style="margin:0"></span> Waiting for your approval · ${esc(r.tool)}</div>
      <p class="q">${esc(r.title)}</p><pre>${esc(r.detail)}</pre><div class="row">
      <button class="btn strong" data-act="answer" data-arg="${b.id}:allowOnce">Allow once</button>
      ${remember ? `<button class="btn" data-act="answer" data-arg="${b.id}:allowForThread">Allow for this thread</button>` : ""}
      <button class="btn danger" data-act="answer" data-arg="${b.id}:deny">Deny</button></div></div>`;
  }
  function renderTranscript() {
    const t = cur(), el = $("#transcript");
    if (!t) { el.innerHTML = `<div class="empty"><h2>Pick up where you left off</h2><p>Select a thread, or start a new one. Each thread keeps its own transcript, branch and worktree.</p><button class="btn strong" data-act="newthread">${ic("plus")} New thread</button></div>`; return; }
    if (!t.blocks.length) { el.innerHTML = `<div class="empty"><h2>What should ${esc(agent(t.agent).label)} work on?</h2><p>Describe the task below. ${t.branch ? `Changes land on <span class="mono">${esc(t.branch)}</span>, in their own worktree.` : "Changes land directly in your checkout."}</p></div>`; return; }
    let html = "", run = [];
    const flush = () => { if (run.length) { html += `<div class="acts">${run.map(actHtml).join("")}</div>`; run = []; } };
    for (const b of t.blocks) {
      if (isAct(b)) { run.push(b); continue; }
      flush();
      if (b.kind === "user") html += `<div class="blk user">${esc(b.text)}${b.replyModel ? `<span class="by">Reply model: ${esc(b.replyModel)}</span>` : ""}</div>`;
      else if (b.kind === "text") html += `<div class="blk text">${md(b.text)}</div>`;
      else if (b.kind === "approval") html += approvalHtml(b, t);
      else if (b.kind === "error") html += `<div class="blk error" role="alert">${esc(b.message)}</div>`;
    }
    flush();
    const last = t.blocks[t.blocks.length - 1];
    if (t.status === "running" && !(last && last.streaming)) html += '<div class="typing" aria-label="Working"><i></i><i></i><i></i></div>';
    el.innerHTML = `<div class="t-inner">${html}</div>`;
    if (S.stick) el.scrollTop = el.scrollHeight;
  }

  /* ---------- Composer ---------- */
  function renderComposer() {
    const t = cur(), ta = $("#msg");
    const off = !t || t.archived;
    ta.disabled = off;
    ta.placeholder = !t ? "Select or create a thread" : t.archived ? "Restore this thread to send a message" : "Message " + agent(t.agent).label + "…";
    $("#cstatus").innerHTML = t ? `<span><span class="glyph ${t.agent === "qwen" ? "q" : ""}">${agent(t.agent).glyph}</span>${esc(model(t))}</span><span>${ic("branch")}${t.branch ? esc(t.branch.replace("hearth/", "")) : "repo"}</span>` : "";
    const busy = !!t && (t.status === "running" || t.status === "approval");
    $("#chint").innerHTML = off ? "" : busy ? '<span class="kbd">⌘.</span> stop' : '<span class="kbd">⌘↵</span> send';
    $("#csend").innerHTML = busy ? `<button class="btn" data-act="stop">${ic("stop")} Stop</button>` : `<button class="btn accent" id="btn-send" data-act="send" ${off || !ta.value.trim() ? "disabled" : ""} aria-label="Send" data-od-id="send">${ic("up")} Send</button>`;
  }

  /* ---------- Changes / Ship panel ---------- */
  function hl(t) {
    const re = /(\/\/.*|\/\*.*?\*\/)|("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|`(?:[^`\\]|\\.)*`)|\b(import|export|from|const|let|return|if|class|interface|type|new|async|await|function|private|undefined|constructor|this|describe|it|expect)\b|\b(\d+)\b/g;
    let out = "", last = 0, m;
    while ((m = re.exec(t))) { out += esc(t.slice(last, m.index)) + `<span class="${m[1] ? "tk-c" : m[2] ? "tk-s" : m[3] ? "tk-k" : "tk-n"}">${esc(m[0])}</span>`; last = re.lastIndex; }
    return out + esc(t.slice(last));
  }
  function diffRows(h) { let o = h.o, n = h.n; return h.rows.map(([k, text]) => { const r = { k, text, o: k !== "a" ? o : null, n: k !== "d" ? n : null }; if (k !== "a") o++; if (k !== "d") n++; return r; }); }
  function diffHtml(file) {
    return file.hunks.map((h) => {
      const rows = diffRows(h);
      let body = "";
      if (!S.split) body = rows.map((r) => `<div class="dl ${r.k === "a" ? "add" : r.k === "d" ? "del" : ""}"><span class="n">${r.o ?? ""}</span><span class="n">${r.n ?? ""}</span><span class="m">${r.k === "a" ? "+" : r.k === "d" ? "−" : ""}</span><span class="c">${hl(r.text)}</span></div>`).join("");
      else {
        const half = (r, side) => (r ? `<div class="half ${r.k === "c" ? "" : r.k === "a" ? "add" : "del"}"><span class="n">${side === "l" ? r.o ?? "" : r.n ?? ""}</span><span class="m">${r.k === "a" ? "+" : r.k === "d" ? "−" : ""}</span><span class="c">${hl(r.text)}</span></div>` : '<div class="half"></div>');
        for (let i = 0; i < rows.length;) {
          if (rows[i].k === "c") { body += `<div class="dl">${half(rows[i], "l")}${half(rows[i], "r")}</div>`; i++; continue; }
          const ds = [], as = [];
          while (i < rows.length && rows[i].k === "d") ds.push(rows[i++]);
          while (i < rows.length && rows[i].k === "a") as.push(rows[i++]);
          for (let j = 0; j < Math.max(ds.length, as.length); j++) body += `<div class="dl">${half(ds[j], "l")}${half(as[j], "r")}</div>`;
        }
      }
      return `<div class="hunk-h mono">${esc(h.header)}</div>${body}`;
    }).join("");
  }
  function scopeFiles(t) {
    if (!hasDiff(t)) return { files: [], note: "No files changed in this thread yet." };
    if (S.scope === "worktree") return { files: HD.worktreeFiles };
    const turn = HD.turns.find((x) => x.id === S.turnId);
    if (!turn || t.id !== "t1") return { files: [], note: "No turns to review." };
    if (!turn.available) return { files: [], note: "Snapshot unavailable for this turn." };
    return { files: turn.files };
  }
  function changesHtml(t) {
    const sc = scopeFiles(t);
    const fid = sc.files.includes(S.fileId) ? S.fileId : sc.files[0];
    const bar = t.branch ? `<div class="panel-bar"><div class="seg" role="group" aria-label="Scope"><button data-act="scope" data-arg="turn" aria-pressed="${S.scope === "turn"}">By turn</button><button data-act="scope" data-arg="worktree" aria-pressed="${S.scope === "worktree"}">Whole worktree</button></div>
      <span class="muted" style="font-size:12px">${S.scope === "worktree" ? `All changes on ${esc(t.branch)} against ${esc(t.base)}` : "What the agent changed in one turn"}</span></div>`
      : `<div class="panel-bar"><span class="muted" style="font-size:12px">Working in repo: only per-turn changes are available.</span></div>`;
    const chips = S.scope === "turn" && t.id === "t1" ? `<div class="turns" style="padding-top:10px">${HD.turns.map((x) => `<button class="turn-chip" data-act="turn" data-arg="${x.id}" aria-pressed="${x.id === S.turnId}" ${x.available ? "" : "disabled"}>${esc(x.label)}</button>`).join("")}</div>` : "";
    if (!sc.files.length) return bar + chips + `<div class="panel-empty"><div><b>Nothing to review</b>${esc(sc.note)}</div></div>`;
    const f = HD.files[fid];
    return bar + chips + `<div class="changes"><nav class="files" aria-label="Changed files">${sc.files.map((k) => `<button class="file" data-act="openfile" data-arg="${k}" aria-current="${k === fid}" title="${esc(HD.files[k].path)}"><span class="st ${HD.files[k].status}">${HD.files[k].status}</span><span class="fn">${esc(HD.files[k].path)}‎</span></button>`).join("")}</nav>
      <div class="diff-wrap"><div class="diff-top"><span class="path">${esc(f.path)}</span><div class="seg" role="group" aria-label="Diff layout"><button data-act="layout" data-arg="unified" aria-pressed="${!S.split}">Unified</button><button data-act="layout" data-arg="split" aria-pressed="${S.split}">Side by side</button></div></div>
      <div class="diff ${S.split ? "split" : ""}" tabindex="0" aria-label="File diff">${diffHtml(f)}</div></div></div>`;
  }
  function shipHtml(t) {
    const s = shipOf(t), files = hasDiff(t) ? HD.worktreeFiles.map((k) => HD.files[k]) : [];
    const stagedHtml = (list) => `<div class="staged" aria-label="Files">${list.length ? list.map((f) => `<div><span class="st ${f.status}">${f.status}</span>${esc(f.path)}</div>`).join("") : '<div class="muted">No staged files.</div>'}</div>`;
    const pending = s.commit && !s.reviewed;
    const active = !s.commit ? 1 : !s.pushed ? 2 : 3;
    const cls = (n, done) => `step${done ? " done" : ""}${active === n ? " active" : ""}`;
    const num = (n, done) => `<span class="num">${done ? ic("check") : n}</span>`;
    const btnCls = (n) => (active === n ? "btn accent" : "btn");
    return `<div class="ship" data-od-id="ship-steps">
      <div class="${cls(1, !!s.commit)}">${num(1, !!s.commit)}<div><h3>Commit</h3><p class="sub">${s.commit ? "Committed " + s.commit + " on " + esc(t.branch || "your branch") + "." : "Review what will be committed, then edit the message."}</p>
        ${s.commit ? "" : `<div class="stack">${stagedHtml(files)}<label class="field">Commit message<textarea rows="3" data-bind="msg">${esc(s.msg)}</textarea><span class="hint">Drafted by ${esc(agent(t.agent).label)}. Edit freely.</span></label>
        <div><button class="${btnCls(1)}" id="btn-commit" data-act="commit" ${s.busy || !s.msg.trim() || !files.length ? "disabled" : ""}>${s.busy ? "Committing…" : "Commit staged files"}</button></div></div>`}</div></div>
      <div class="${cls(2, s.pushed)}">${num(2, s.pushed)}<div><h3>Push</h3><p class="sub">${s.pushed ? "Pushed " + esc(t.branch) + " to origin." : "Sends the branch to origin with upstream tracking."}</p>
        ${pending ? `<div class="stack"><div class="note">${ic("alert")}<span>A Git hook changed commit ${s.commit}. Review its files before pushing.</span></div>${stagedHtml([HD.files.session])}<div><button class="btn" data-act="reviewed">Mark commit reviewed</button></div></div>` : ""}
        ${s.pushed ? "" : `<div class="${pending ? "lock" : ""}" style="margin-top:${pending ? 10 : 0}px"><button class="${btnCls(2)}" data-act="push" ${s.busy || pending ? "disabled" : ""}>Push</button></div>`}</div></div>
      <div class="${cls(3, s.pr)}">${num(3, s.pr)}<div><h3>Pull request</h3><p class="sub">${s.pr ? "Opened. It also opened in your browser." : "Drafted from the thread. Nothing is opened until you click."}</p>
        ${s.pr ? `<div class="note ok">${ic("check")}<span>Pull request created for ${esc(t.branch)}.</span></div>` : `<div class="stack"><label class="field">Title<input data-bind="title" value="${esc(s.title)}"></label><label class="field">Description<textarea rows="7" data-bind="body">${esc(s.body)}</textarea></label>
        <div><button class="${btnCls(3)}" id="btn-pr" data-act="openpr" ${s.busy || !s.title.trim() ? "disabled" : ""}>Open pull request</button></div></div>`}</div></div></div>`;
  }
  function renderPanel() {
    const t = cur(), el = $("#panel");
    if (!S.panel || !t) { el.className = ""; el.innerHTML = ""; el.style.display = "none"; return; }
    el.style.display = ""; el.className = "panel";
    el.innerHTML = `<div class="panel-head"><div class="tabs" role="tablist"><button class="tab" role="tab" data-act="tab" data-arg="changes" aria-selected="${S.panel === "changes"}">Changes</button><button class="tab" role="tab" data-act="tab" data-arg="ship" aria-selected="${S.panel === "ship"}">Ship</button></div>
      <button class="btn ghost icon" data-act="closepanel" aria-label="Close panel">${ic("x")}</button></div>${S.panel === "changes" ? changesHtml(t) : shipHtml(t)}`;
  }

  /* ---------- Dialogs ---------- */
  function dlg(title, body, foot, wide) {
    return `<div class="scrim" data-act="scrim"><div class="dialog${wide ? " wide" : ""}" role="dialog" aria-modal="true" aria-label="${esc(title)}"><header><h2>${esc(title)}</h2><button class="btn ghost icon" data-act="closedialog" aria-label="Close">${ic("x")}</button></header><div class="dbody">${body}</div><footer>${foot}</footer></div></div>`;
  }
  function dialogHtml() {
    const d = S.dialog; if (!d) return "";
    if (d.kind === "new") {
      const wt = d.mode === "worktree";
      return dlg("New thread", `<p class="lead">in <b style="font-weight:500">${esc(proj(d.project).name)}</b></p>
        <div class="field">Agent<div class="opts" role="radiogroup" aria-label="Agent">${HD.agents.map((a) => `<button class="opt" role="radio" aria-checked="${a.id === d.agent}" data-act="d-agent" data-arg="${a.id}"><span class="glyph ${a.id === "qwen" ? "q" : ""}">${a.glyph}</span><span><b>${esc(a.label)}</b><span class="d">Installed and ready</span></span></button>`).join("")}</div></div>
        <div class="field">Where should it work?<div class="opts" role="radiogroup" aria-label="Working directory">
          <button class="opt" role="radio" aria-checked="${wt}" data-act="d-mode" data-arg="worktree"><span><b>New worktree (recommended)</b><span class="d">Its own branch, hearth/&lt;title&gt;, so your checkout stays clean.</span></span></button>
          <button class="opt" role="radio" aria-checked="${!wt}" data-act="d-mode" data-arg="repo"><span><b>Work in repo</b><span class="d">Edits happen directly in your current checkout.</span></span></button></div></div>
        ${wt ? `<label class="field">Base branch<input data-bind="newBase" value="${esc(d.base)}" autocomplete="off"><span class="err" id="base-err" ${d.base.trim() ? "hidden" : ""}>Choose a base for the worktree.</span></label>
          <details class="adv"><summary>Advanced</summary><label class="field">Worktree parent folder<input data-bind="newParent" value="${esc(d.parent)}" placeholder="Default: sibling .hearth-worktrees"></label></details>` : ""}`,
        `<button class="btn" data-act="closedialog">Cancel</button><button class="btn accent" id="btn-create" data-act="create" ${wt && !d.base.trim() ? "disabled" : ""}>Create thread</button>`);
    }
    if (d.kind === "handoff") {
      const t = cur();
      return dlg("Hand off this thread", `<p class="lead">Start a sub-thread with another agent in the same worktree, so files carry over. The message below is built locally from this transcript. Edit it before it is sent.</p>
        <div class="field">Hand off to<div class="seg" role="group" aria-label="Target agent">${d.targets.map((a) => `<button data-act="d-target" data-arg="${a.id}" aria-pressed="${a.id === d.target}">${esc(a.label)}</button>`).join("")}</div></div>
        <label class="field">Hand-off message<textarea rows="9" data-bind="handoffText">${esc(d.text)}</textarea></label>`,
        `<button class="btn" data-act="closedialog">Cancel</button><button class="btn accent" id="btn-handoff" data-act="starthandoff" ${d.text.trim() ? "" : "disabled"}>Start with ${esc(agent(d.target).label)}</button>`, true);
    }
    if (d.kind === "usage") {
      const max = Math.max(...HD.usage.map((r) => r.input + r.output));
      return dlg("Usage", `<p class="lead">Computed from this Mac's Hearth data. Never sent anywhere. <span class="muted">(Sample figures in this prototype.)</span></p>
        <table class="use"><thead><tr><th>Agent · model</th><th>Turns</th><th>Input</th><th>Output</th><th>Cache read</th><th>Cache write</th></tr></thead><tbody>${HD.usage.map((r) => `<tr><td>${esc(r.agent)} · ${esc(r.model)}<span class="bar"><i style="width:${Math.round(((r.input + r.output) / max) * 100)}%"></i></span></td><td>${r.turns}</td><td>${fmt(r.input)}</td><td>${fmt(r.output)}</td><td>${fmt(r.cacheRead)}</td><td>${fmt(r.cacheWrite)}</td></tr>`).join("")}</tbody></table>`,
        `<button class="btn" data-act="closedialog">Close</button>`, true);
    }
    if (d.kind === "project") return dlg("Add project", `<p class="lead">Pick a local git repository. Hearth only reads inside project folders you add.</p><label class="field">Project path<input data-bind="projectPath" value="${esc(d.path)}" placeholder="/path/to/repo" autocomplete="off"></label>`,
      `<button class="btn" data-act="closedialog">Cancel</button><button class="btn accent" id="btn-addproject" data-act="addprojectgo" ${d.path.trim() ? "" : "disabled"}>Add project</button>`);
    if (d.kind === "cleanup") {
      const t = cur(), path = `~/code/.hearth-worktrees/${t.project}/${esc(t.branch.replace("hearth/", ""))}`;
      if (d.confirm) return dlg("Are you sure?", `<p class="lead">${d.confirm === "remove" ? `Remove the clean worktree at <span class="mono">${path}</span>? The branch is kept. Hearth refuses if there are uncommitted changes.` : `Delete branch <span class="mono">${esc(t.branch)}</span>? This cannot be undone from Hearth.`}</p>`,
        `<button class="btn" data-act="cleanup">Back</button><button class="btn strong" data-act="cleanupgo">Confirm ${d.confirm === "remove" ? "removal" : "deletion"}</button>`);
      return dlg("Worktree cleanup", `<p class="lead">Worktree: <span class="mono">${path}</span></p><div class="opts">
        <div class="opt"><span style="flex:1"><b>Remove worktree</b><span class="d">Deletes the folder. The branch stays.</span></span><button class="btn danger sm" data-act="d-confirm" data-arg="remove">Remove…</button></div>
        <div class="opt"><span style="flex:1"><b>Delete branch</b><span class="d">Removes ${esc(t.branch)} from the repository.</span></span><button class="btn danger sm" data-act="d-confirm" data-arg="branch">Delete…</button></div></div>`, `<button class="btn" data-act="closedialog">Done</button>`);
    }
    return "";
  }
  let lastFocus = null, wasOpen = false;
  function renderLayer() {
    const html = dialogHtml(), mount = $("#layer"), a = document.activeElement, inLayer = mount.contains(a);
    if (!wasOpen && html) lastFocus = a;
    const key = inLayer ? (a.dataset.bind ? `[data-bind="${a.dataset.bind}"]` : a.dataset.act ? `[data-act="${a.dataset.act}"]${a.dataset.arg ? `[data-arg="${a.dataset.arg}"]` : ""}` : null) : null;
    mount.innerHTML = html + (S.toast ? `<div class="toast" role="status">${esc(S.toast)}</div>` : "");
    if (html) {
      let target = key && mount.querySelector(key);
      if (!target && (inLayer || !wasOpen)) target = mount.querySelector("input,textarea,.opt[aria-checked=true],button.btn:not(.ghost)") || mount.querySelector("button");
      target?.focus();
    } else if (wasOpen && lastFocus && document.contains(lastFocus)) lastFocus.focus();
    wasOpen = !!html;
  }

  function render() { renderSidebar(); renderHead(); renderBanners(); renderTranscript(); renderComposer(); renderPanel(); renderLayer(); }

  /* ---------- Simulated agent ---------- */
  function clearRun(t) { (timers[t.id] || []).forEach(clearTimeout); clearInterval(timers[t.id + "i"]); timers[t.id] = []; const l = t.blocks[t.blocks.length - 1]; if (l) l.streaming = false; }
  function later(t, ms, fn) { (timers[t.id] ||= []).push(setTimeout(fn, ms)); }
  let uid = 100;
  function runReply(t) {
    t.status = "running"; S.stick = true;
    later(t, 600, () => { t.blocks.push({ id: "g" + uid++, kind: "reasoning", text: "Reading the request and checking which files are involved before changing anything." }); renderAll(); });
    later(t, 1300, () => {
      const text = "Understood. I'd start by reading the relevant files and then make the change in small steps. (Prototype reply: no agent is connected here.)";
      const b = { id: "g" + uid++, kind: "text", text: "", streaming: true }; t.blocks.push(b);
      const words = text.split(" "); let i = 0;
      timers[t.id + "i"] = setInterval(() => { b.text += (i ? " " : "") + words[i++]; if (i >= words.length) { clearInterval(timers[t.id + "i"]); b.streaming = false; t.status = "idle"; } renderAll(); }, 55);
    });
    renderAll();
  }
  function renderAll() { const t = cur(); renderSidebar(); renderHead(); renderTranscript(); renderComposer(); if (S.panel === "ship") { /* keep inputs */ } if (t) renderBanners(); }
  function send() {
    const t = cur(), ta = $("#msg"), text = ta.value.trim();
    if (!t || t.archived || t.status !== "idle" || !text) return;
    S.stick = true;
    if (t.title === "New thread") t.title = text.length > 44 ? text.slice(0, 44).trimEnd() + "…" : text;
    t.blocks.push({ id: "u" + uid++, kind: "user", text, replyModel: model(t) });
    ta.value = ""; S.drafts[t.id] = ""; fit(); runReply(t);
  }
  function stop() {
    const t = cur(); if (!t || (t.status !== "running" && t.status !== "approval")) return;
    clearRun(t); t.blocks.forEach((b) => { if (b.kind === "approval" && !b.answer) b.answer = "deny"; }); t.status = "idle"; renderAll();
  }
  function answer(blockId, decision) {
    const t = cur(), b = t.blocks.find((x) => x.id === blockId); if (!b || b.answer) return;
    b.answer = decision; t.status = "running"; S.stick = true; renderAll();
    later(t, 700, () => {
      if (decision === "deny") t.blocks.push({ id: "g" + uid++, kind: "text", text: "Understood. I won't run the full suite. Tell me what you'd like checked instead." });
      else { t.blocks.push({ id: "g" + uid++, kind: "command", command: b.request.detail, exitCode: 0 }); t.blocks.push({ id: "g" + uid++, kind: "text", text: "The full api suite passes: 212 tests, no failures. Ready to commit when you are." }); }
      t.status = "idle"; renderAll();
    });
  }

  /* ---------- Actions ---------- */
  function fit() { const ta = $("#msg"); ta.style.height = "auto"; ta.style.height = Math.min(ta.scrollHeight, 220) + "px"; }
  function select(id) { S.active = id; S.menu = null; S.stick = true; $("#msg").value = S.drafts[id] || ""; fit(); render(); }
  function openNew(pid) {
    const t = cur(); pid = pid || (t ? t.project : HD.projects[0].id);
    S.dialog = { kind: "new", project: pid, agent: "claude", mode: "worktree", base: proj(pid).base, parent: "" }; renderLayer();
  }
  function handoffText(t) {
    const users = t.blocks.filter((b) => b.kind === "user"), files = [...new Set(t.blocks.filter((b) => b.kind === "fileEdit").map((b) => b.path))];
    return `Hand-off from ${agent(t.agent).label} (${model(t)}).\n\nGoal: ${users[0]?.text ?? "(none yet)"}\nLatest instruction: ${users[users.length - 1]?.text ?? "(none yet)"}\n\nFiles touched: ${files.length ? files.join(", ") : "none"}\nWorking in: ${t.branch ?? "the repo checkout"}\n\nContinue from here.`;
  }
  const A = {
    select: (a) => select(a), toggleproj: (a) => { const p = proj(a); p.open = !p.open; renderSidebar(); },
    togglearch: () => { S.showArch = !S.showArch; renderSidebar(); }, newthread: (a) => openNew(a), usage: () => { S.dialog = { kind: "usage" }; renderLayer(); },
    addproject: () => { S.dialog = { kind: "project", path: "" }; renderLayer(); },
    menu: (a) => { S.menu = S.menu === a ? null : a; renderHead(); },
    setmodel: (a) => { const t = cur(); t.model = a; S.menu = null; render(); toast("Model changed to " + model(t) + ". Context is kept."); },
    panel: (a) => { S.panel = S.panel === a ? null : a; renderHead(); renderPanel(); },
    tab: (a) => { S.panel = a; renderHead(); renderPanel(); },
    closepanel: () => { S.panel = null; renderHead(); renderPanel(); },
    scope: (a) => { S.scope = a; S.fileId = null; renderPanel(); }, turn: (a) => { S.turnId = a; S.fileId = null; renderPanel(); },
    layout: (a) => { S.split = a === "split"; renderPanel(); }, openfile: (a) => { S.fileId = a; if (S.panel !== "changes") { S.panel = "changes"; renderHead(); } renderPanel(); },
    toggle: (a) => { S.open[a] = !S.open[a]; S.stick = false; renderTranscript(); },
    answer: (a) => { const [b, d] = a.split(":"); answer(b, d); }, send, stop,
    archive: () => { const t = cur(); t.archived = !t.archived; S.menu = null; if (t.archived && S.panel === "ship") S.panel = null; render(); toast(t.archived ? "Thread archived." : "Thread restored."); },
    handoff: () => { const t = cur(), targets = HD.agents.filter((a) => a.id !== t.agent); S.menu = null; S.dialog = { kind: "handoff", targets, target: targets[0].id, text: handoffText(t) }; renderHead(); renderLayer(); },
    "d-target": (a) => { S.dialog.target = a; renderLayer(); }, "d-agent": (a) => { S.dialog.agent = a; renderLayer(); }, "d-mode": (a) => { S.dialog.mode = a; renderLayer(); },
    "d-confirm": (a) => { S.dialog.confirm = a; renderLayer(); },
    cleanup: () => { S.menu = null; S.dialog = { kind: "cleanup" }; renderHead(); renderLayer(); },
    cleanupgo: () => { const what = S.dialog.confirm; S.dialog = null; renderLayer(); toast(what === "remove" ? "Worktree removed. The branch was kept." : "Branch deleted."); },
    closedialog: () => { S.dialog = null; renderLayer(); }, scrim: () => {},
    create: () => {
      const d = S.dialog; if (d.mode === "worktree" && !d.base.trim()) return;
      const t = { id: "n" + uid++, project: d.project, title: "New thread", agent: d.agent, model: agent(d.agent).models[0].id, branch: d.mode === "worktree" ? "hearth/new-thread-" + uid : null, base: d.base, status: "idle", archived: false, blocks: [], stat: { a: 0, d: 0 } };
      HD.threads.unshift(t); proj(d.project).open = true; S.dialog = null; select(t.id); $("#msg").focus();
    },
    starthandoff: () => {
      const d = S.dialog, t = cur(), c = { id: "h" + uid++, project: t.project, parent: t.id, title: "Hand-off: " + t.title, agent: d.target, model: agent(d.target).models[0].id, branch: t.branch, base: t.base, status: "idle", archived: false, stat: { a: 0, d: 0 },
        blocks: [{ id: "u" + uid++, kind: "user", text: d.text, replyModel: agent(d.target).models[0].label }] };
      HD.threads.push(c); S.dialog = null; select(c.id); runReply(c);
    },
    addprojectgo: () => { const p = S.dialog.path.trim(), name = p.split("/").filter(Boolean).pop() || p; HD.projects.push({ id: "p" + uid++, name, path: p, base: "main", open: true }); S.dialog = null; renderSidebar(); renderLayer(); toast("Added " + name + "."); },
    commit: () => { const s = shipOf(cur()); if (!s.msg.trim()) return; s.busy = true; renderPanel(); setTimeout(() => { s.busy = false; s.commit = "3f9a1c2"; renderPanel(); }, 800); },
    reviewed: () => { shipOf(cur()).reviewed = true; renderPanel(); },
    push: () => { const s = shipOf(cur()); s.busy = true; renderPanel(); setTimeout(() => { s.busy = false; s.pushed = true; renderPanel(); }, 900); },
    openpr: () => { const s = shipOf(cur()); if (!s.title.trim()) return; s.busy = true; renderPanel(); setTimeout(() => { s.busy = false; s.pr = true; renderPanel(); toast("Pull request opened."); }, 900); },
  };
  document.addEventListener("click", (e) => {
    const el = e.target.closest("[data-act]");
    if (!e.target.closest(".pop") && !(el && el.dataset.act === "menu") && S.menu) { S.menu = null; renderHead(); }
    if (!el || el.disabled) return;
    if (el.dataset.act === "scrim") { if (e.target === el) A.closedialog(); return; }
    A[el.dataset.act]?.(el.dataset.arg);
  });
  document.addEventListener("input", (e) => {
    const k = e.target.dataset.bind; if (!k) return;
    const t = cur(), v = e.target.value, set = (id, ok) => { const b = document.getElementById(id); if (b) b.disabled = !ok; };
    if (k === "msg") { shipOf(t).msg = v; set("btn-commit", v.trim() && hasDiff(t)); }
    if (k === "title") { shipOf(t).title = v; set("btn-pr", v.trim()); }
    if (k === "body") shipOf(t).body = v;
    if (k === "handoffText") { S.dialog.text = v; set("btn-handoff", v.trim()); }
    if (k === "newBase") { S.dialog.base = v; set("btn-create", v.trim()); const er = document.getElementById("base-err"); if (er) er.hidden = !!v.trim(); }
    if (k === "newParent") S.dialog.parent = v;
    if (k === "projectPath") { S.dialog.path = v; set("btn-addproject", v.trim()); }
  });
  $("#msg").addEventListener("input", (e) => { const t = cur(); if (t) S.drafts[t.id] = e.target.value; fit(); const b = document.getElementById("btn-send"); if (b) b.disabled = !e.target.value.trim() || !t || t.archived || t.status === "approval"; });
  $("#transcript").addEventListener("scroll", (e) => { const el = e.currentTarget; S.stick = el.scrollHeight - el.scrollTop - el.clientHeight < 80; });
  document.addEventListener("keydown", (e) => {
    const mod = e.metaKey || e.ctrlKey;
    if (mod && e.key === "Enter" && e.target.id === "msg") { e.preventDefault(); send(); }
    else if (mod && e.key === ".") { e.preventDefault(); stop(); }
    else if (e.key === "Escape") { if (S.dialog) { S.dialog = null; renderLayer(); } else if (S.menu) { S.menu = null; renderHead(); } }
    else if (e.key === "Tab" && S.dialog) {
      const f = [...$("#layer").querySelectorAll("button:not(:disabled),input,textarea,summary")]; if (!f.length) return;
      const i = f.indexOf(document.activeElement);
      if (e.shiftKey && i <= 0) { e.preventDefault(); f[f.length - 1].focus(); } else if (!e.shiftKey && i === f.length - 1) { e.preventDefault(); f[0].focus(); }
    }
  });
  fit(); render();
})();

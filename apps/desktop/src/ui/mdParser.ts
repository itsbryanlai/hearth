// Small Markdown subset parser for agent prose (spec §7.2). Pure and DOM-free so a Web Worker can run it.
// Output is plain data; the renderer turns it into React elements, so raw HTML is only ever text.

export type Inline =
  | { t: "text"; v: string }
  | { t: "code"; v: string }
  | { t: "strong" | "em" | "del"; c: Inline[] }
  | { t: "link"; url: string; c: Inline[] }
  | { t: "br" };

export type MdNode =
  | { t: "p"; c: Inline[] }
  | { t: "h"; level: number; c: Inline[] }
  | { t: "code"; lang: string; v: string }
  | { t: "quote"; c: MdNode[] }
  | { t: "hr" }
  | { t: "list"; ordered: boolean; start: number; items: MdNode[][] }
  | { t: "pre"; v: string };

const FENCE_OPEN = /^ {0,3}(`{3,}|~{3,})[ \t]*([^`\s]*)[^`]*$/;
const HEADING = /^ {0,3}(#{1,4})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$/;
const HR = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
const BULLET = /^( {0,3})[-*+][ \t]+(\S.*)$/;
const ORDERED = /^( {0,3})(\d{1,9})[.)][ \t]+(\S.*)$/;
const QUOTE = /^ {0,3}>[ \t]?(.*)$/;
const TABLE = /^[ \t]*\|/;

const isBlank = (l: string) => l.trim() === "";
const indentOf = (l: string) => l.length - l.trimStart().length;

function fenceClosed(line: string, open: string): boolean {
  const t = line.trim();
  return t.length >= open.length && t === open[0]!.repeat(t.length);
}

/** Lines that end a paragraph. */
function interrupts(line: string): boolean {
  if (FENCE_OPEN.test(line) || HEADING.test(line) || HR.test(line) || QUOTE.test(line) || TABLE.test(line)) return true;
  if (BULLET.test(line)) return true;
  const o = ORDERED.exec(line);
  return o !== null && o[2] === "1";
}

export function parseMarkdown(text: string): MdNode[] {
  return parseBlocks(text.replace(/\r\n?/g, "\n").split("\n"));
}

function parseBlocks(lines: string[]): MdNode[] {
  const out: MdNode[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i]!;
    if (isBlank(line)) { i++; continue; }

    const fence = FENCE_OPEN.exec(line);
    if (fence) {
      const open = fence[1]!;
      const body: string[] = [];
      i++;
      while (i < lines.length && !fenceClosed(lines[i]!, open)) body.push(lines[i++]!);
      i++; // closing fence (or end of text: an open fence still renders as code)
      out.push({ t: "code", lang: fence[2] ?? "", v: body.join("\n") });
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      out.push({ t: "h", level: heading[1]!.length, c: parseInline(heading[2]!) });
      i++;
      continue;
    }
    if (HR.test(line)) { out.push({ t: "hr" }); i++; continue; }
    if (QUOTE.test(line)) {
      const body: string[] = [];
      while (i < lines.length && QUOTE.test(lines[i]!)) body.push(QUOTE.exec(lines[i++]!)![1]!);
      out.push({ t: "quote", c: parseBlocks(body) });
      continue;
    }
    if (BULLET.test(line) || ORDERED.test(line)) {
      i = parseList(lines, i, out);
      continue;
    }
    if (TABLE.test(line)) {
      const rows: string[] = [];
      while (i < lines.length && TABLE.test(lines[i]!)) rows.push(lines[i++]!);
      out.push({ t: "pre", v: rows.join("\n") });
      continue;
    }
    const para: string[] = [line];
    i++;
    while (i < lines.length && !isBlank(lines[i]!) && !interrupts(lines[i]!)) para.push(lines[i++]!);
    out.push({ t: "p", c: parseInline(para.join("\n")) });
  }
  return out;
}

function marker(line: string): { ordered: boolean; indent: number; start: number; width: number; rest: string } | null {
  const b = BULLET.exec(line);
  if (b) return { ordered: false, indent: b[1]!.length, start: 1, width: line.length - b[2]!.length, rest: b[2]! };
  const o = ORDERED.exec(line);
  if (o) return { ordered: true, indent: o[1]!.length, start: Number(o[2]), width: line.length - o[3]!.length, rest: o[3]! };
  return null;
}

/** Parses one list starting at `from`; returns the index after it. */
function parseList(lines: string[], from: number, out: MdNode[]): number {
  const first = marker(lines[from]!)!;
  const items: MdNode[][] = [];
  let i = from;
  while (i < lines.length) {
    const m = marker(lines[i]!);
    if (!m || m.ordered !== first.ordered || m.indent > first.indent + 1) break;
    const item: string[] = [m.rest];
    i++;
    while (i < lines.length) {
      const l = lines[i]!;
      if (isBlank(l)) {
        let j = i;
        while (j < lines.length && isBlank(lines[j]!)) j++;
        if (j < lines.length && indentOf(lines[j]!) >= m.indent + 2) { item.push(""); i++; continue; }
        break;
      }
      const ind = indentOf(l);
      if (ind >= m.indent + 2) { item.push(l.slice(Math.min(ind, m.width))); i++; continue; }
      if (marker(l) || interrupts(l)) break;
      item.push(l); // lazy continuation of the paragraph
      i++;
    }
    items.push(parseBlocks(item));
    // A blank line between items keeps the list going when the next item is the same kind.
    let j = i;
    while (j < lines.length && isBlank(lines[j]!)) j++;
    const next = j < lines.length ? marker(lines[j]!) : null;
    if (next && next.ordered === first.ordered && next.indent <= first.indent + 1) i = j;
  }
  out.push({ t: "list", ordered: first.ordered, start: first.start, items });
  return i;
}

const ESCAPABLE = /[\\`*_{}[\]()#+\-.!~|<>]/;

export function parseInline(s: string): Inline[] {
  const out: Inline[] = [];
  let buf = "";
  let i = 0;
  const flush = () => { if (buf) { out.push({ t: "text", v: buf }); buf = ""; } };

  while (i < s.length) {
    const ch = s[i]!;
    if (ch === "\\") {
      const next = s[i + 1];
      if (next === "\n") { flush(); out.push({ t: "br" }); i += 2; continue; }
      if (next !== undefined && ESCAPABLE.test(next)) { buf += next; i += 2; continue; }
      buf += ch; i++; continue;
    }
    if (ch === "`") {
      let k = 1;
      while (s[i + k] === "`") k++;
      const run = "`".repeat(k);
      let j = s.indexOf(run, i + k);
      while (j !== -1 && s[j + k] === "`") {
        while (s[j] === "`") j++;
        j = s.indexOf(run, j);
      }
      if (j !== -1) {
        flush();
        let v = s.slice(i + k, j).replace(/\n/g, " ");
        if (v.length > 1 && v.startsWith(" ") && v.endsWith(" ") && v.trim() !== "") v = v.slice(1, -1);
        out.push({ t: "code", v });
        i = j + k;
      } else { buf += run; i += k; }
      continue;
    }
    if (ch === "\n") {
      if (/ {2,}$/.test(buf)) { buf = buf.replace(/ +$/, ""); flush(); out.push({ t: "br" }); }
      else buf = buf.replace(/ +$/, "") + " ";
      i++;
      continue;
    }
    if (ch === "*" || ch === "_" || ch === "~") {
      const two = s[i + 1] === ch;
      if (ch === "~" && !two) { buf += ch; i++; continue; }
      const mark = two ? ch + ch : ch;
      const after = s[i + mark.length];
      const intraword = ch === "_" && i > 0 && /\w/.test(s[i - 1]!);
      if (after === undefined || /\s/.test(after) || intraword) { buf += mark; i += mark.length; continue; }
      let j = i + mark.length;
      let close = -1;
      while (j < s.length) {
        j = s.indexOf(mark, j);
        if (j === -1) break;
        if (!two && s[j + 1] === ch) { j += 2; continue; } // skip a ** run inside *...*
        const before = s[j - 1]!;
        const following = s[j + mark.length];
        if (!/\s/.test(before) && !(ch === "_" && following !== undefined && /\w/.test(following))) { close = j; break; }
        j += mark.length;
      }
      if (close === -1) { buf += mark; i += mark.length; continue; }
      flush();
      out.push({ t: ch === "~" ? "del" : two ? "strong" : "em", c: parseInline(s.slice(i + mark.length, close)) });
      i = close + mark.length;
      continue;
    }
    if (ch === "[") {
      const link = matchLink(s, i);
      if (link) {
        flush();
        out.push({ t: "link", url: link.url, c: parseInline(link.label) });
        i = link.end;
        continue;
      }
    }
    if (ch === "<") {
      const auto = /^<(https?:\/\/[^\s<>]+)>/.exec(s.slice(i, i + 2048));
      if (auto) { flush(); out.push({ t: "link", url: auto[1]!, c: [{ t: "text", v: auto[1]! }] }); i += auto[0].length; continue; }
    }
    if (ch === "h" && (i === 0 || !/\w/.test(s[i - 1]!))) {
      const bare = /^https?:\/\/[^\s<>]+/.exec(s.slice(i, i + 2048));
      if (bare) {
        const url = bare[0].replace(/[.,;:!?)\]'"]+$/, "");
        flush();
        out.push({ t: "link", url, c: [{ t: "text", v: url }] });
        i += url.length;
        continue;
      }
    }
    buf += ch;
    i++;
  }
  flush();
  return out;
}

function matchLink(s: string, at: number): { label: string; url: string; end: number } | null {
  let depth = 0;
  let j = at;
  for (; j < s.length; j++) {
    if (s[j] === "\\") { j++; continue; }
    if (s[j] === "[") depth++;
    else if (s[j] === "]" && --depth === 0) break;
  }
  if (j >= s.length || s[j + 1] !== "(") return null;
  let k = j + 2;
  let parens = 1;
  for (; k < s.length; k++) {
    if (s[k] === "\n") return null;
    if (s[k] === "(") parens++;
    else if (s[k] === ")" && --parens === 0) break;
  }
  if (k >= s.length) return null;
  const url = s.slice(j + 2, k).trim().replace(/\s+"[^"]*"$/, "").replace(/^<(.*)>$/, "$1");
  return { label: s.slice(at + 1, j), url, end: k + 1 };
}

/** Top-level segments split at blank lines outside fences; an indented segment continues a list. */
export function splitSegments(text: string): string[] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const segs: string[][] = [];
  let cur: string[] = [];
  let fence: string | null = null;
  let pendingBlank = 0;
  for (const line of lines) {
    if (fence) {
      cur.push(line);
      if (fenceClosed(line, fence)) fence = null;
      continue;
    }
    if (isBlank(line)) { if (cur.length) pendingBlank++; continue; }
    if (pendingBlank > 0) {
      const listy = cur.length > 0 && marker(cur[0]!) !== null;
      if (listy && (indentOf(line) >= 2 || marker(line))) { for (let n = 0; n < pendingBlank; n++) cur.push(""); }
      else { segs.push(cur); cur = []; }
      pendingBlank = 0;
    }
    cur.push(line);
    const f = FENCE_OPEN.exec(line);
    if (f) fence = f[1]!;
  }
  if (cur.length) segs.push(cur);
  return segs.map((s) => s.join("\n"));
}

import { act, cleanup, render } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { BlockView } from "./Blocks";
import { LONG_SEGMENT, Markdown } from "./Markdown";
import * as parser from "./mdParser";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const view = (text: string, streaming = false) => render(<Markdown text={text} streaming={streaming} />).container;

// Fails if a construct is left as raw markup instead of being rendered.
test.each([
  ["heading", "## Plan\n\nbody", (c: HTMLElement) => c.querySelector("h2")?.textContent === "Plan"],
  ["bullet list", "- one\n- two", (c: HTMLElement) => [...c.querySelectorAll("ul > li")].map((l) => l.textContent).join() === "one,two"],
  ["ordered list with nesting", "1. a\n   - inner\n2. b", (c: HTMLElement) => c.querySelectorAll("ol > li").length === 2 && c.querySelector("ol ul li")?.textContent === "inner"],
  ["fenced code keeps lang and text", "```rust\nfn main() {}\n```", (c: HTMLElement) => c.querySelector("pre code")?.textContent === "fn main() {}" && c.querySelector(".md-lang")?.textContent === "rust"],
  ["inline code", "run `cargo test` now", (c: HTMLElement) => c.querySelector("p code")?.textContent === "cargo test"],
  ["bold italic strike", "**b** and *i* and ~~s~~", (c: HTMLElement) => c.querySelector("strong")?.textContent === "b" && c.querySelector("em")?.textContent === "i" && c.querySelector("del")?.textContent === "s"],
  ["block quote", "> quoted", (c: HTMLElement) => c.querySelector("blockquote")?.textContent === "quoted"],
  ["table as preformatted", "| a | b |\n|---|---|\n| 1 | 2 |", (c: HTMLElement) => c.querySelector("pre.md-table")?.textContent?.startsWith("| a | b |") === true],
])("renders %s", (_name, input, ok) => {
  const c = view(input);
  expect(ok(c)).toBe(true);
  expect(c.textContent).not.toMatch(/\*\*|```|~~/);
});

// Fails if raw HTML in agent text becomes real elements.
test("raw HTML in agent text is shown as text and creates no elements", () => {
  const c = view('<img src=x onerror="alert(1)">\n\n<script>alert(1)</script>');
  expect(c.querySelector("img, script")).toBeNull();
  expect(c.textContent).toContain("<img src=x");
  expect(c.textContent).toContain("<script>");
});

// Fails if a link becomes navigable.
test("a link renders without href and keeps the URL on hover", () => {
  const a = "https://" + "docs.test/x";
  const b = "https://" + "site.test/y";
  const c = view(`see [docs](${a}) and ${b}`);
  expect(c.querySelector("a, [href]")).toBeNull();
  expect([...c.querySelectorAll(".md-link")].map((l) => l.getAttribute("title"))).toEqual([a, b]);
});

// Fails if an open fence shows raw backticks while the code streams in.
test("an unclosed fence renders the code so far as a code block while streaming", () => {
  const c = view("Here:\n\n```ts\nconst a = 1;\nconst b", true);
  expect(c.querySelector("pre code")?.textContent).toBe("const a = 1;\nconst b");
  expect(c.textContent).not.toContain("```");
});

const blockView = (block: Parameters<typeof BlockView>[0]["block"], streaming = false) =>
  render(<BlockView block={block} threadId="t" turnIndex={0} remembersApprovals={false} streaming={streaming} onAnswer={() => {}} />).container;

// Fails if agent text blocks in the transcript path are shown as raw markup instead of Markdown.
test("agent text blocks render as Markdown through BlockView", () => {
  const c = blockView({ id: 1, kind: "text", text: "## Title\n\n**bold** and `code`" });
  expect(c.querySelector("h2")?.textContent).toBe("Title");
  expect(c.querySelector("strong")?.textContent).toBe("bold");
  expect(c.querySelector("code")?.textContent).toBe("code");
});

// Fails if user messages are run through the Markdown renderer.
test("user messages stay literal", () => {
  const c = blockView({ id: 1, kind: "user", text: "**keep** `these`", replyModel: "" });
  expect(c.textContent).toContain("**keep** `these`");
  expect(c.querySelector("strong, code")).toBeNull();
});

// Fails if a long finished block is parsed on the UI thread or shows nothing before the worker answers.
test("a finished block over 16 KB goes to the worker and shows plain text until it answers", async () => {
  const sent: string[] = [];
  let worker: StubWorker | undefined;
  class StubWorker {
    onmessage: ((e: MessageEvent) => void) | null = null;
    onerror = null;
    constructor() { worker = Object.assign(this); }
    postMessage(m: string) { sent.push(m); }
    terminate() {}
  }
  vi.stubGlobal("Worker", StubWorker);
  const text = "**bold** " + "x".repeat(LONG_SEGMENT);
  const c = view(text, false);
  expect(sent).toEqual([text]);
  expect(c.querySelector("strong")).toBeNull();
  expect(c.textContent).toContain("**bold**");
  await act(async () => {
    worker!.onmessage!({ data: [{ t: "p", c: [{ t: "strong", c: [{ t: "text", v: "bold" }] }] }] } as MessageEvent);
  });
  expect(c.querySelector("strong")?.textContent).toBe("bold");
});

// Fails if a long segment is parsed or sent to a worker per frame while still streaming.
test("a streaming block over 16 KB stays plain text and starts no worker", () => {
  const made = vi.fn();
  vi.stubGlobal("Worker", class { constructor() { made(); } });
  const c = view("**bold** " + "x".repeat(LONG_SEGMENT), true);
  expect(made).not.toHaveBeenCalled();
  expect(c.querySelector("strong")).toBeNull();
});

// Fails if a finished text block that scrolls out and back in is split and parsed again.
test("a remounted finished text block is not re-parsed", () => {
  const split = vi.spyOn(parser, "splitSegments");
  const text = "remount me\n\nsecond **segment**";
  view(text).ownerDocument.body.innerHTML = "";
  cleanup();
  const calls = split.mock.calls.length;
  const c = view(text);
  expect(c.querySelector("strong")?.textContent).toBe("segment");
  expect(split.mock.calls.length).toBe(calls);
  split.mockRestore();
});

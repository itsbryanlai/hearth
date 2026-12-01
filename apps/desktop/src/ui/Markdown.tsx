import { memo, useEffect, useState } from "react";
import { parseMarkdown, splitSegments, type Inline, type MdNode } from "./mdParser";

/** A segment above this renders as plain text while streaming, and is parsed in a worker once finished. */
export const LONG_SEGMENT = 16 * 1024;

const segmentCache = new Map<string, MdNode[]>();
/** Finished text, split and parsed: a row that scrolls back into view renders without parsing. */
const finishedCache = new Map<string, MdNode[][]>();

function parseFinished(text: string, segments: string[]): MdNode[][] {
  let parsed = finishedCache.get(text);
  if (!parsed) {
    // Drop the oldest entry (Map keeps insertion order), not the whole cache.
    if (finishedCache.size >= 1500) finishedCache.delete(finishedCache.keys().next().value as string);
    parsed = segments.map((seg) => parseSegment(seg, true));
    finishedCache.set(text, parsed);
  }
  return parsed;
}
const workerCache = new Map<string, MdNode[]>();

/** Finished (non-tail) segments are frozen: parsed once, keyed by their text. */
function parseSegment(text: string, frozen: boolean): MdNode[] {
  if (!frozen) return parseMarkdown(text);
  let nodes = segmentCache.get(text);
  if (!nodes) {
    if (segmentCache.size > 500) segmentCache.clear();
    nodes = parseMarkdown(text);
    segmentCache.set(text, nodes);
  }
  return nodes;
}

function useWorkerParse(text: string, enabled: boolean): MdNode[] | undefined {
  const cached = enabled ? workerCache.get(text) : undefined;
  const [done, setDone] = useState<{ text: string; nodes: MdNode[] } | null>(null);
  useEffect(() => {
    if (!enabled || cached || typeof Worker === "undefined") return;
    let worker: Worker | undefined;
    try {
      worker = new Worker(new URL("./mdParser.worker.ts", import.meta.url), { type: "module" });
      worker.onmessage = (event: MessageEvent<MdNode[] | null>) => {
        if (event.data) {
          if (workerCache.size > 20) workerCache.clear();
          workerCache.set(text, event.data);
          setDone({ text, nodes: event.data });
        }
        worker?.terminate();
      };
      worker.onerror = () => worker?.terminate();
      worker.postMessage(text);
    } catch {
      worker?.terminate();
      worker = undefined;
    }
    return () => {
      if (worker) {
        worker.onmessage = null;
        worker.terminate();
      }
    };
  }, [text, enabled, cached]);
  if (!enabled) return undefined;
  return cached ?? (done?.text === text ? done.nodes : undefined);
}

export const Markdown = memo(function Markdown({ text, streaming }: { text: string; streaming: boolean }) {
  const cached = streaming ? undefined : finishedCache.get(text);
  if (cached) return <>{cached.map((nodes, i) => <Nodes key={i} nodes={nodes} />)}</>;
  return <MarkdownBody text={text} streaming={streaming} />;
});

function MarkdownBody({ text, streaming }: { text: string; streaming: boolean }) {
  const segments = splitSegments(text);
  const long = segments.some((s) => s.length > LONG_SEGMENT);
  const parsed = useWorkerParse(text, long && !streaming);
  if (long) return parsed ? <Nodes nodes={parsed} /> : <div className="md-plain">{text}</div>;
  if (!streaming) return <>{parseFinished(text, segments).map((nodes, i) => <Nodes key={i} nodes={nodes} />)}</>;
  const lastIndex = segments.length - 1;
  return (
    <>
      {segments.map((seg, i) => (
        <Nodes key={i} nodes={parseSegment(seg, !(streaming && i === lastIndex))} />
      ))}
    </>
  );
}

const Nodes = memo(function Nodes({ nodes }: { nodes: MdNode[] }) {
  return <>{nodes.map((n, i) => <NodeView key={i} node={n} />)}</>;
});

function NodeView({ node }: { node: MdNode }) {
  switch (node.t) {
    case "p":
      return <p><Inlines inlines={node.c} /></p>;
    case "h": {
      const Tag = (["h1", "h2", "h3", "h4"] as const)[node.level - 1] ?? "h4";
      return <Tag><Inlines inlines={node.c} /></Tag>;
    }
    case "code":
      return (
        <div className="md-code">
          {node.lang ? <span className="md-lang">{node.lang}</span> : null}
          <pre><code>{node.v}</code></pre>
        </div>
      );
    case "quote":
      return <blockquote><Nodes nodes={node.c} /></blockquote>;
    case "hr":
      return <hr />;
    case "pre":
      return <pre className="md-table">{node.v}</pre>;
    case "list": {
      const items = node.items.map((item, i) => <li key={i}><Nodes nodes={item} /></li>);
      return node.ordered ? <ol start={node.start}>{items}</ol> : <ul>{items}</ul>;
    }
  }
}

function Inlines({ inlines }: { inlines: Inline[] }) {
  return <>{inlines.map((n, i) => <InlineView key={i} node={n} />)}</>;
}

function InlineView({ node }: { node: Inline }) {
  switch (node.t) {
    case "text":
      return <>{node.v}</>;
    case "code":
      return <code>{node.v}</code>;
    case "strong":
      return <strong><Inlines inlines={node.c} /></strong>;
    case "em":
      return <em><Inlines inlines={node.c} /></em>;
    case "del":
      return <del><Inlines inlines={node.c} /></del>;
    case "br":
      return <br />;
    case "link":
      // No href: Hearth does not navigate; the URL is visible on hover.
      return <span className="md-link" title={node.url}><Inlines inlines={node.c} /></span>;
  }
}

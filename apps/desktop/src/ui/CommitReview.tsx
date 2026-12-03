import { useVirtualizer } from "@tanstack/react-virtual";
import { useRef } from "react";
import type { StagedReview } from "../ipc/contract";

const ROW = 28;
const MAX_HEIGHT = 150;

/** Files to commit (or of a hook-changed commit), virtualized: a status letter and the path. */
export function StagedFiles({ files, label = "Changes to commit" }: { files: StagedReview["files"]; label?: string }) {
  const scrollRef = useRef<HTMLDivElement>(null);
  // eslint-disable-next-line react-hooks/incompatible-library
  const rows = useVirtualizer({ count: files.length, getScrollElement: () => scrollRef.current, estimateSize: () => ROW, overscan: 6 });
  const decoder = new TextDecoder();
  return (
    <div ref={scrollRef} className="staged" aria-label={label} style={{ height: Math.min(MAX_HEIGHT, files.length * ROW) }}>
      <div style={{ height: rows.getTotalSize(), position: "relative" }}>
        {rows.getVirtualItems().map((row) => {
          const file = files[row.index];
          if (!file) return null;
          const letter = file.status.slice(0, 1).toUpperCase();
          return (
            <div key={row.key} className="staged-file" style={{ transform: `translateY(${row.start}px)` }}>
              <span className={`st ${letter}`}>{letter}</span>
              {decoder.decode(new Uint8Array(file.path))}
            </div>
          );
        })}
      </div>
    </div>
  );
}

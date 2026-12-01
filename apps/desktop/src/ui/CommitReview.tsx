import { useVirtualizer } from "@tanstack/react-virtual";
import { useRef } from "react";
import type { StagedReview } from "../ipc/contract";

const ROW = 28;
const MAX_HEIGHT = 150;

/** Staged (or hook-changed) files, virtualized: a status letter and the path. */
export function StagedFiles({ files }: { files: StagedReview["files"] }) {
  const scrollRef = useRef<HTMLDivElement>(null);
  // eslint-disable-next-line react-hooks/incompatible-library
  const rows = useVirtualizer({ count: files.length, getScrollElement: () => scrollRef.current, estimateSize: () => ROW, overscan: 6 });
  const decoder = new TextDecoder();
  return (
    <div ref={scrollRef} className="staged" aria-label="Staged files" style={{ height: Math.min(MAX_HEIGHT, files.length * ROW) }}>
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

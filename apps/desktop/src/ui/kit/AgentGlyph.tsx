const LETTERS: Record<string, string> = { "claude-code": "C", "qwen-code": "Q" };

export function AgentGlyph({ agent, label }: { agent: string; label: string }) {
  const letter = LETTERS[agent] ?? (agent[0]?.toUpperCase() || "?");
  return (
    <span className={agent === "qwen-code" ? "glyph q" : "glyph"} title={label}>
      {letter}
    </span>
  );
}

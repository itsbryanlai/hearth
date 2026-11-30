# Hearth redesign: brand spec

Source: the active Claude design system (`design-system-claude`, DESIGN.md). Tokens are read from it, not guessed.

One sentence: a warm parchment workspace where serif carries the conversation and quiet sans carries the tooling, with terracotta reserved for the single action that moves work forward.

## Tokens (OKLch, with the design-system hex they come from)

| Token | Light | Dark |
|---|---|---|
| `--bg` | oklch(0.963 0.008 100) `#f5f4ed` Parchment | oklch(0.18 0.003 100) `#141413` Near Black |
| `--surface` | oklch(0.982 0.005 100) `#faf9f5` Ivory | oklch(0.225 0.003 100) `#1d1d1b` |
| `--fg` | oklch(0.18 0.003 100) `#141413` | oklch(0.982 0.005 100) `#faf9f5` |
| `--muted` | oklch(0.46 0.008 100) `#5e5d59` Olive Gray | oklch(0.77 0.01 100) `#b0aea5` Warm Silver |
| `--border` | oklch(0.9 0.012 100) `#e8e6dc` Border Warm | oklch(0.3 0.003 100) `#30302e` |
| `--accent` | oklch(0.53 0.125 40) `#b5573a` (Terracotta `#c96442`, deepened so Ivory text clears 4.5:1) | oklch(0.7 0.12 40) `#d97757` Coral |

## Type

- Display / conversation: `Georgia` (stand-in for Anthropic Serif), weight 500 only
- UI body: `system-ui` (stand-in for Anthropic Sans)
- Code and diffs: `ui-monospace, SFMono-Regular, Menlo`

No web fonts: Hearth's CSP forbids remote origins (AGENTS.md rule 2).

## Observed rules

1. Serif for what you read (thread titles, agent replies, dialog titles); sans for what you operate.
2. Depth from 1px warm rings and surface shifts, never heavy shadows; one whisper shadow for floating layers.
3. All neutrals warm; no cool grays. Diff colors are muted green and clay, not saturated.
4. Terracotta appears on at most two controls per screen: Send and the active ship step.
5. Radii 8px controls, 12px inputs and cards, 16px dialogs.

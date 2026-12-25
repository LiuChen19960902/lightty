export type DiffLine =
  | { kind: "hunk"; text: string }
  | { kind: "context"; oldLine: number; newLine: number; text: string }
  | { kind: "add"; newLine: number; text: string }
  | { kind: "del"; oldLine: number; text: string };

export interface SplitRow {
  kind: "hunk" | "pair";
  header?: string;
  left?: { line: number; text: string; kind: "context" | "del" };
  right?: { line: number; text: string; kind: "context" | "add" };
}

export interface ParsedDiff {
  lines: DiffLine[];
  split: SplitRow[];
  added: number;
  removed: number;
}

const HUNK_RE = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/;
const MAX_LINE_CHARS = 4000;

function clip(text: string) {
  return text.length > MAX_LINE_CHARS ? text.slice(0, MAX_LINE_CHARS) + " ... (line truncated)" : text;
}

export function parseUnifiedDiff(raw: string): ParsedDiff {
  const lines: DiffLine[] = [];
  let added = 0;
  let removed = 0;
  let oldLine = 0;
  let newLine = 0;
  let inHunk = false;

  for (const line of raw.split(/\r?\n/)) {
    const hunk = HUNK_RE.exec(line);
    if (hunk) {
      oldLine = Number(hunk[1]);
      newLine = Number(hunk[2]);
      inHunk = true;
      lines.push({ kind: "hunk", text: clip(line) });
      continue;
    }
    if (!inHunk) continue;
    if (line.startsWith("\\ No newline at end of file")) continue;
    if (line.startsWith("+")) {
      added++;
      lines.push({ kind: "add", newLine: newLine++, text: clip(line.slice(1)) });
    } else if (line.startsWith("-")) {
      removed++;
      lines.push({ kind: "del", oldLine: oldLine++, text: clip(line.slice(1)) });
    } else if (line.startsWith(" ")) {
      lines.push({ kind: "context", oldLine: oldLine++, newLine: newLine++, text: clip(line.slice(1)) });
    }
  }

  // Pair consecutive deletion blocks with adjacent addition blocks to build side-by-side rows.
  const split: SplitRow[] = [];
  let i = 0;
  while (i < lines.length) {
    const cur = lines[i];
    if (cur.kind === "hunk") {
      split.push({ kind: "hunk", header: cur.text });
      i++;
      continue;
    }
    if (cur.kind === "context") {
      split.push({
        kind: "pair",
        left: { line: cur.oldLine, text: cur.text, kind: "context" },
        right: { line: cur.newLine, text: cur.text, kind: "context" },
      });
      i++;
      continue;
    }
    const dels: Extract<DiffLine, { kind: "del" }>[] = [];
    const adds: Extract<DiffLine, { kind: "add" }>[] = [];
    while (i < lines.length && lines[i].kind === "del") {
      dels.push(lines[i] as Extract<DiffLine, { kind: "del" }>);
      i++;
    }
    while (i < lines.length && lines[i].kind === "add") {
      adds.push(lines[i] as Extract<DiffLine, { kind: "add" }>);
      i++;
    }
    const rows = Math.max(dels.length, adds.length);
    for (let k = 0; k < rows; k++) {
      const d = dels[k];
      const a = adds[k];
      split.push({
        kind: "pair",
        left: d ? { line: d.oldLine, text: d.text, kind: "del" } : undefined,
        right: a ? { line: a.newLine, text: a.text, kind: "add" } : undefined,
      });
    }
  }

  return { lines, split, added, removed };
}

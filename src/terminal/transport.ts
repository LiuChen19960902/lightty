type Key = Pick<KeyboardEvent, "ctrlKey" | "altKey" | "metaKey" | "shiftKey" | "isComposing" | "key"> & {
  code?: string;
  keyCode?: number;
  getModifierState?: (keyArg: string) => boolean;
};

const CODE_TO_BASE: Record<string, number> = {
  Minus: 45,
  Equal: 61,
  BracketLeft: 91,
  BracketRight: 93,
  Backslash: 92,
  Semicolon: 59,
  Quote: 39,
  Backquote: 96,
  Comma: 44,
  Period: 46,
  Slash: 47,
};

const SHIFTED_TO_BASE: Record<string, number> = {
  "!": 49,
  "@": 50,
  "#": 51,
  $: 52,
  "%": 53,
  "^": 54,
  "&": 55,
  "*": 56,
  "(": 57,
  ")": 48,
  _: 45,
  "+": 61,
  "{": 91,
  "}": 93,
  "|": 92,
  ":": 59,
  '"': 39,
  "~": 96,
  "<": 44,
  ">": 46,
  "?": 47,
};

const PURE_MODIFIERS = new Set(["Shift", "Control", "Alt", "Meta", "AltGraph", "CapsLock"]);

function baseCodepoint(event: Key): number | undefined {
  const code = event.code ?? "";
  if (/^Key[A-Z]$/.test(code)) return code.charCodeAt(3) + 32;
  if (/^Digit[0-9]$/.test(code)) return code.charCodeAt(5);
  if (code in CODE_TO_BASE) return CODE_TO_BASE[code];
  if (event.key.length === 1) {
    const ch = event.key;
    const cp = ch.charCodeAt(0);
    if (cp >= 65 && cp <= 90) return cp + 32;
    if (ch in SHIFTED_TO_BASE) return SHIFTED_TO_BASE[ch];
    if (cp >= 33 && cp <= 126) return cp;
  }
  return undefined;
}

export function encodeTerminalKey(
  event: Key,
  kittyFlags = 0,
  modifyOtherKeys = 0,
): string | undefined {
  if (event.metaKey || event.isComposing || event.keyCode === 229 || PURE_MODIFIERS.has(event.key))
    return;
  if (event.getModifierState?.("AltGraph")) return;

  const mod = 1 + (event.shiftKey ? 1 : 0) + (event.altKey ? 2 : 0) + (event.ctrlKey ? 4 : 0);

  // mosh-server strips Kitty negotiation, so modified Enter always keeps the CSI u / modifyOtherKeys fallback.
  if (event.key === "Enter") {
    if (mod === 1) return kittyFlags & 8 ? "\x1b[13u" : undefined;
    if (!kittyFlags && modifyOtherKeys >= 1) return `\x1b[27;${mod};13~`;
    return `\x1b[13;${mod}u`;
  }

  const disambiguate = (kittyFlags & 1) !== 0;
  const reportAlternates = (kittyFlags & 4) !== 0;
  const reportAll = (kittyFlags & 8) !== 0;

  if (kittyFlags > 0 && (disambiguate || reportAll)) {
    if (event.key === "Escape") {
      return mod === 1 ? "\x1b[27u" : `\x1b[27;${mod}u`;
    }
    if (event.key === "Tab") {
      if (mod === 1) return reportAll ? "\x1b[9u" : undefined;
      // Preserve legacy Shift+Tab for programs without Kitty enabled; use CSI u when Ctrl/Alt is held.
      if (mod === 2 && !reportAll) return undefined;
      return `\x1b[9;${mod}u`;
    }
    if (event.key === "Backspace") {
      if (mod === 1) return reportAll ? "\x1b[127u" : undefined;
      return `\x1b[127;${mod}u`;
    }
    if (event.key === " ") {
      if (mod === 1) return undefined;
      return `\x1b[32;${mod}u`;
    }
    if (event.ctrlKey || event.altKey) {
      const base = baseCodepoint(event);
      if (base !== undefined) {
        if (reportAlternates && event.shiftKey && event.key.length === 1) {
          const shifted = event.key.charCodeAt(0);
          if (shifted !== base && shifted >= 33 && shifted <= 126) {
            return `\x1b[${base}:${shifted};${mod}u`;
          }
        }
        return `\x1b[${base};${mod}u`;
      }
    }
    return undefined;
  }

  if (modifyOtherKeys >= 1 && mod > 1) {
    if (event.key === "Escape") return `\x1b[27;${mod};27~`;
    if (event.key === "Tab" && (event.ctrlKey || event.altKey)) return `\x1b[27;${mod};9~`;
    if (event.key === "Backspace") return `\x1b[27;${mod};127~`;
    if (event.key === " ") return `\x1b[27;${mod};32~`;
    if (event.ctrlKey && (event.shiftKey || event.altKey)) {
      const base = baseCodepoint(event);
      if (base !== undefined) {
        const code =
          event.shiftKey && event.key.length === 1 && event.key.charCodeAt(0) >= 33
            ? event.key.charCodeAt(0)
            : base;
        return `\x1b[27;${mod};${code}~`;
      }
    }
  }
  return undefined;
}

export function modifiedEnter(event: Key, kittyFlags = 0, modifyOtherKeys = 0): string | undefined {
  return event.key === "Enter" ? encodeTerminalKey(event, kittyFlags, modifyOtherKeys) : undefined;
}

/**
 * When mouse tracking is off (e.g. mosh or plain shell) and there is no active selection,
 * Shift+left-mousedown in xterm.js enters _handleIncrementalClick and bails because selectionStart
 * is empty, preventing drag selection. Strip shiftKey only when mouseTrackingMode === "none" and
 * no selection exists; preserve shiftKey to bypass mouse tracking or extend an existing selection.
 */
export function shouldNormalizeShiftSelection(
  event: Pick<MouseEvent, "button" | "shiftKey" | "ctrlKey" | "metaKey">,
  mouseTrackingMode: string,
  hasSelection: boolean,
): boolean {
  return (
    event.button === 0 &&
    event.shiftKey &&
    !event.ctrlKey &&
    !event.metaKey &&
    mouseTrackingMode === "none" &&
    !hasSelection
  );
}

/**
 * Under ?1003h (any) mouse tracking, hover mousemove after releasing left-click fires
 * triggerDataEvent(isUserInput=true) -> onUserInput -> SelectionService.clearSelection(),
 * clearing the selection immediately on mouseup. Suppress hover reports while a local selection
 * exists with no mouse buttons pressed, resuming as soon as selection is copied or cleared.
 */
export function shouldSuppressHoverMouseReport(
  event: Pick<MouseEvent, "buttons">,
  mouseTrackingMode: string,
  hasSelection: boolean,
): boolean {
  return event.buttons === 0 && mouseTrackingMode === "any" && hasSelection;
}

/**
 * When a terminal selection exists, Ctrl+C (with or without Shift) copies it instead of sending
 * SIGINT if Shift is released early. Without a selection, return false so Ctrl+C sends ^C and
 * Ctrl+Shift+C passes through to TUIs.
 */
export function shouldCopySelectionOnKey(event: Key, hasSelection: boolean): boolean {
  return (
    hasSelection &&
    event.ctrlKey &&
    !event.altKey &&
    !event.metaKey &&
    !event.isComposing &&
    event.key.toLowerCase() === "c"
  );
}

export type ShortcutAction =
  | "sidebar"
  | "copy"
  | "paste"
  | "close-file"
  | "save"
  | "zoom-in"
  | "zoom-out"
  | "zoom-reset";

export function shortcut(event: Key, terminal: boolean): ShortcutAction | undefined {
  if (!event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return;
  const code = event.code ?? "";
  // Terminal font zoom: supports main keyboard and numpad; deliberately reserves Ctrl+Shift+- (Ctrl+_) for terminal undo.
  if (code === "Equal" || code === "NumpadAdd" || (!event.shiftKey && event.key === "=") || event.key === "+")
    return "zoom-in";
  if ((!event.shiftKey && (code === "Minus" || event.key === "-")) || code === "NumpadSubtract")
    return "zoom-out";
  if ((!event.shiftKey && (code === "Digit0" || event.key === "0")) || code === "Numpad0")
    return "zoom-reset";

  const key = event.key.toLowerCase();
  if (event.shiftKey) {
    if (key === "b") return "sidebar";
    if (terminal && key === "c") return "copy";
    if (terminal && key === "v") return "paste";
  } else if (!terminal) {
    if (key === "w") return "close-file";
    if (key === "s") return "save";
  }
}

const MAX_OSC52_BASE64 = 2_800_000;
const utf8Decoder = new TextDecoder("utf-8", { fatal: false });

function decodeBase64Utf8(raw: string): string | undefined {
  const cleaned = raw.replace(/\s+/g, "");
  if (!cleaned || cleaned.length > MAX_OSC52_BASE64) return undefined;
  try {
    const bin = atob(cleaned);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return utf8Decoder.decode(bytes);
  } catch {
    return undefined;
  }
}

/** Parse OSC 52 clipboard write sequence (write-only; rejects "?" clipboard read queries). */
export function parseOsc52(payload: string): string | undefined {
  const sep = payload.indexOf(";");
  if (sep < 0) return undefined;
  const target = payload.slice(0, sep);
  const data = payload.slice(sep + 1);
  if (data === "?" || !data) return undefined;
  if (target !== "" && !/^[cps0-7]+$/.test(target)) return undefined;
  if (target !== "" && !target.includes("c") && !target.includes("p")) return undefined;
  return decodeBase64Utf8(data);
}

export type TerminalNotification = { title: string; body: string };

function cleanNoticeText(text: string) {
  return text.replace(/[\x00-\x08\x0b-\x1f\x7f]/g, "").trim();
}

/** Parse OSC 9 notifications (automatically ignores ConEmu/Windows Terminal 9;4 progress sequences). */
export function parseOsc9(payload: string): TerminalNotification | undefined {
  if (/^4;/.test(payload)) return undefined;
  const body = cleanNoticeText(payload);
  return body ? { title: "Lightty", body } : undefined;
}

/** Parse chunked Kitty OSC 99 desktop notification protocol. */
export function createOsc99Parser() {
  const pending = new Map<string, { title: string; body: string }>();
  return (payload: string): TerminalNotification | undefined => {
    const sep = payload.indexOf(";");
    if (sep < 0) return undefined;
    const metaRaw = payload.slice(0, sep);
    const bodyRaw = payload.slice(sep + 1);
    let id = "";
    let part = "title";
    let done = true;
    let encoded = false;
    if (metaRaw) {
      for (const token of metaRaw.split(":")) {
        const eq = token.indexOf("=");
        if (eq <= 0) continue;
        const k = token.slice(0, eq);
        const v = token.slice(eq + 1);
        if (k === "i") id = v;
        else if (k === "p") part = v;
        else if (k === "d") done = v !== "0";
        else if (k === "e") encoded = v === "1";
      }
    }
    const decoded = encoded ? (decodeBase64Utf8(bodyRaw) ?? "") : bodyRaw;
    const text = cleanNoticeText(decoded);
    const key = id || "__default__";
    const entry = pending.get(key) ?? { title: "", body: "" };
    if (part === "body") entry.body = entry.body ? entry.body + text : text;
    else if (part === "title") entry.title = entry.title ? entry.title + text : text;
    if (!done) {
      if (pending.size >= 16 && !pending.has(key)) {
        const oldest = pending.keys().next().value;
        if (oldest !== undefined) pending.delete(oldest);
      }
      pending.set(key, entry);
      return undefined;
    }
    pending.delete(key);
    if (!entry.title && !entry.body) return undefined;
    return { title: entry.title || "Lightty", body: entry.body };
  };
}

export const binaryBytes = (data: string) => Uint8Array.from(data, (c) => c.charCodeAt(0));

export function createTransport(
  write: (id: number, data: Uint8Array) => Promise<void>,
  ack: (id: number, bytes: number) => Promise<void>,
  fail: (error: unknown) => void,
) {
  let id: number | undefined;
  let disposed = false;
  let credit = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const pending: Uint8Array[] = [];
  let ordered = Promise.resolve();

  function flush() {
    clearTimeout(timer);
    timer = undefined;
    if (disposed || !id || !credit) return;
    const bytes = credit;
    credit = 0;
    void ack(id, bytes).catch(fail);
  }

  function input(data: Uint8Array) {
    if (disposed || !data.byteLength) return ordered;
    if (!id) {
      pending.push(data);
      return ordered;
    }
    const target = id;
    ordered = ordered
      .then(async () => {
        for (let i = 0; !disposed && i < data.length; i += 65536) {
          await write(target, data.length <= 65536 ? data : data.slice(i, i + 65536));
        }
      })
      .catch(fail);
    return ordered;
  }

  return {
    input,
    bind(ptyId: number) {
      if (disposed) return;
      id = ptyId;
      // Both prompt output and keyboard input may arrive before the spawn response.
      flush();
      for (const data of pending) input(data);
      pending.length = 0;
    },
    consumed(bytes: number) {
      if (disposed) return;
      credit += bytes;
      if (!id) return;
      if (credit >= 32768) flush();
      else timer ??= setTimeout(flush, 16);
    },
    dispose() {
      disposed = true;
      clearTimeout(timer);
      pending.length = 0;
    },
  };
}

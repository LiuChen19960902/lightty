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

  // mosh-server 会剥离 Kitty 协商，因此带修饰的 Enter 始终保留 CSI u / modifyOtherKeys 回退。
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
      // 保留普通 Shift+Tab 的传统序列以兼容未启用 Kitty 的子程序；带 Ctrl/Alt 时走 CSI u。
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
 * xterm.js 在未开启鼠标追踪时（如 mosh 或普通 shell），若尚无选区却按住 Shift+左键按下，
 * 会进入 _handleIncrementalClick 并因 selectionStart 为空直接返回，导致无法拖拽选中。
 * 此处仅在无选区且 mouseTrackingMode === "none" 时剥离 shiftKey 以正常起选；
 * 开启鼠标追踪时保留 shiftKey 触发原生强制选区，已有选区时保留 Shift+单击扩展选区。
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
 * xterm.js 在 ?1003h (any) 模式下，松开左键后的无按键悬停 mousemove 会以 isUserInput=true
 * 触发 triggerDataEvent -> onUserInput -> SelectionService.clearSelection()，导致选区一松手就消失。
 * 存在本地选区且未按住鼠标按键时暂缓向终端上报悬停移动，复制或取消选区后立即恢复。
 */
export function shouldSuppressHoverMouseReport(
  event: Pick<MouseEvent, "buttons">,
  mouseTrackingMode: string,
  hasSelection: boolean,
): boolean {
  return event.buttons === 0 && mouseTrackingMode === "any" && hasSelection;
}

/**
 * 终端存在选区时，Ctrl+C（无论是否按住 Shift）直接复制选区，避免松开 Shift 后按 Ctrl+C 误发 SIGINT。
 * 无选区时返回 false，保持 Ctrl+C 透传 ^C、Ctrl+Shift+C 透传给 TUI。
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
  // 终端字号缩放：支持主键盘与小键盘；刻意保留 Ctrl+Shift+- (Ctrl+_) 给终端撤销。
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

/** 解析 OSC 52 剪贴板写入序列（仅允许写入，拒绝 "?" 剪贴板读取查询）。 */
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

/** 解析 OSC 9 通知（自动忽略 ConEmu/Windows Terminal 的 9;4 进度条序列）。 */
export function parseOsc9(payload: string): TerminalNotification | undefined {
  if (/^4;/.test(payload)) return undefined;
  const body = cleanNoticeText(payload);
  return body ? { title: "Lightty", body } : undefined;
}

/** 解析 Kitty OSC 99 分片桌面通知协议。 */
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
      // 提示符和键盘输入都可能早于创建响应。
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

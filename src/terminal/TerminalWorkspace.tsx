import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { FolderOpen, FolderRoot, FolderPlus, RotateCw, SquareTerminal } from "lucide-react";
import { basename, isLocalServiceUrl, oscDirectory, type WorkspaceStore } from "../state/workspaceStore";
import type { PtyInfo, PtyCwdChanged, PtyExited, TerminalTab } from "../types/domain";
import {
  binaryBytes,
  createOsc99Parser,
  createTransport,
  encodeTerminalKey,
  parseOsc52,
  parseOsc9,
  shortcut,
  shouldCopySelectionOnKey,
  shouldNormalizeShiftSelection,
  shouldSuppressHoverMouseReport,
  type TerminalNotification,
} from "./transport";
import "@xterm/xterm/css/xterm.css";

const light: ITheme = {
  background: "#ffffff",
  foreground: "#17171a",
  cursor: "#17171a",
  cursorAccent: "#ffffff",
  selectionBackground: "#d4d4d8",
  selectionInactiveBackground: "#e4e4e7",
  black: "#18181b",
  red: "#c82333",
  green: "#157a49",
  yellow: "#9a6000",
  blue: "#1d5bbf",
  magenta: "#8b35a0",
  cyan: "#0b6e82",
  white: "#d4d4d8",
  brightBlack: "#63636b",
  brightRed: "#dc2626",
  brightGreen: "#168a52",
  brightYellow: "#b47100",
  brightBlue: "#2563eb",
  brightMagenta: "#a23db8",
  brightCyan: "#0e859c",
  brightWhite: "#fafafa",
};
const dark: ITheme = {
  background: "#0d0d0f",
  foreground: "#ededf0",
  cursor: "#ededf0",
  cursorAccent: "#0d0d0f",
  selectionBackground: "#32323a",
  selectionInactiveBackground: "#25252b",
  black: "#18181c",
  red: "#f87171",
  green: "#6ee7a8",
  yellow: "#f3c977",
  blue: "#7cb4fc",
  magenta: "#d2a2f7",
  cyan: "#6ed6dc",
  white: "#d4d4dc",
  brightBlack: "#7a7a85",
  brightRed: "#fca5a5",
  brightGreen: "#86efac",
  brightYellow: "#fde09b",
  brightBlue: "#93c5fd",
  brightMagenta: "#e2bfff",
  brightCyan: "#8be9ef",
  brightWhite: "#ffffff",
};

type TerminalHandle = {
  stage: HTMLDivElement;
  paste: (text: string) => void;
  focus: () => void;
};

type DragPayload = {
  paths?: string[];
  position?: { x: number; y: number };
};

function pointInRect(pos: { x: number; y: number } | undefined, rect: DOMRect) {
  if (!pos || rect.width <= 0 || rect.height <= 0) return false;
  const dpr = window.devicePixelRatio || 1;
  const x = pos.x / dpr;
  const y = pos.y / dpr;
  return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
}

function mountTerminal(host: HTMLDivElement, store: WorkspaceStore, tab: TerminalTab) {
  const session = store.ready!;
  const { distro } = session;
  const target = tab.remote ? "ssh://" + distro + "/" + tab.remote.host : distro;
  let disposed = false;
  const listeners: UnlistenFn[] = [];
  const earlyCwd = new Map<number, PtyCwdChanged>();
  let id: number | undefined;
  const earlyExits = new Map<number, PtyExited>();
  const current = () => store.ready === session;
  function stopListening() {
    for (const off of listeners.splice(0)) store.run(Promise.resolve(off()));
    earlyCwd.clear();
    earlyExits.clear();
  }
  // Open URLs only on Ctrl+click; loopback URLs in local spaces open in the built-in service preview, external URLs open in the default browser.
  const openLink = (event: MouseEvent, url: string) => {
    if (!event.ctrlKey || !/^https?:\/\//i.test(url)) return;
    if (!tab.remote && !store.space.remote && isLocalServiceUrl(url)) {
      store.openServicePreview(url);
      return;
    }
    store.run(invoke("open_external_url", { url }));
  };
  const term = new Terminal({
    fontFamily: '"Cascadia Mono", Consolas, "Liberation Mono", monospace',
    fontSize: store.terminalFontSize,
    lineHeight: 1.25,
    cursorBlink: true,
    allowProposedApi: true,
    scrollback: 5000,
    theme: store.dark ? dark : light,
    minimumContrastRatio: 4.5,
    windowOptions: { getCellSizePixels: true, getWinSizePixels: true },
    linkHandler: { activate: openLink },
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.loadAddon(new WebLinksAddon(openLink));
  term.open(host);
  const report = (error: unknown) => {
    if (!disposed && current() && tab.state.kind !== "exited") {
      store.error = String(error);
      store.changed();
    }
  };
  const io = createTransport(
    (pty, bytes) =>
      invoke("pty_write", bytes, {
        headers: { "x-wsl-distro": encodeURIComponent(distro), "x-wsl-pty": String(pty) },
      }),
    (pty_id, bytes) => invoke("pty_ack", { distro, pty_id, bytes }),
    report,
  );
  const encoder = new TextEncoder();
  const kittyStack: number[] = [];
  const kittyFlags = () => kittyStack.at(-1) ?? 0;
  let modifyOtherKeys = 0;
  let colorSchemeReport = false;
  let lastDark = store.dark;

  const osc99 = createOsc99Parser();
  function notify(notice: TerminalNotification | undefined, playSound: boolean) {
    if (disposed || !current()) return;
    const backgroundTab = store.activeTerminalId !== tab.id;
    if (backgroundTab && !tab.attention) {
      tab.attention = true;
      store.changed();
    }
    const unfocused = !document.hasFocus();
    if (unfocused || backgroundTab) {
      void invoke("notify_terminal", { play_sound: playSound }).catch(() => {});
      if (notice && unfocused && typeof Notification !== "undefined" && Notification.permission === "granted") {
        try {
          new Notification(notice.title, { body: notice.body || undefined });
        } catch {
          // Ignore restricted notification environments.
        }
      }
    }
  }

  term.onData((data) => void io.input(encoder.encode(data)));
  term.onBinary((data) => void io.input(binaryBytes(data)));
  term.onBell(() => notify(undefined, true));

  term.parser.registerCsiHandler({ prefix: ">", final: "u" }, (params) => {
    const flags = typeof params[0] === "number" ? params[0] : 0;
    if (kittyStack.length >= 32) kittyStack.shift();
    kittyStack.push(flags);
    return true;
  });
  term.parser.registerCsiHandler({ prefix: "<", final: "u" }, (params) => {
    const count = Math.max(1, typeof params[0] === "number" ? params[0] : 1);
    kittyStack.splice(Math.max(0, kittyStack.length - count));
    return true;
  });
  term.parser.registerCsiHandler({ prefix: "=", final: "u" }, (params) => {
    const flags = typeof params[0] === "number" ? params[0] : 0;
    const mode = typeof params[1] === "number" ? params[1] : 1;
    const prev = kittyFlags();
    const next = mode === 2 ? prev | flags : mode === 3 ? prev & ~flags : flags;
    if (kittyStack.length) kittyStack[kittyStack.length - 1] = next;
    else kittyStack.push(next);
    return true;
  });
  term.parser.registerCsiHandler({ prefix: "?", final: "u" }, () => {
    void io.input(encoder.encode(`\x1b[?${kittyFlags()}u`));
    return true;
  });
  term.parser.registerCsiHandler({ prefix: ">", final: "m" }, (params) => {
    if (!params.length) {
      modifyOtherKeys = 0;
      return true;
    }
    if (params[0] !== 4) return false;
    modifyOtherKeys = typeof params[1] === "number" ? params[1] : 0;
    return true;
  });
  // DECSET ?2031h/l and CSI ?996n color-scheme sync protocol (consume only 2031/996; pass other params through to xterm).
  term.parser.registerCsiHandler({ prefix: "?", final: "h" }, (params) => {
    if (params.includes(2031)) {
      colorSchemeReport = true;
      return params.length === 1;
    }
    return false;
  });
  term.parser.registerCsiHandler({ prefix: "?", final: "l" }, (params) => {
    if (params.includes(2031)) {
      colorSchemeReport = false;
      return params.length === 1;
    }
    return false;
  });
  term.parser.registerCsiHandler({ prefix: "?", final: "n" }, (params) => {
    if (params[0] === 996) {
      void io.input(encoder.encode(store.dark ? "\x1b[?997;1n" : "\x1b[?997;2n"));
      return true;
    }
    return false;
  });
  term.parser.registerCsiHandler({ prefix: "?", intermediates: "$", final: "p" }, (params) => {
    if (params[0] === 2031) {
      void io.input(encoder.encode(`\x1b[?2031;${colorSchemeReport ? 1 : 2}$y`));
      return true;
    }
    return false;
  });

  term.parser.registerOscHandler(7, (value) => {
    const cwd = oscDirectory(value);
    if (cwd && current() && !disposed) {
      store.oscCwd(tab, cwd);
    }
    return true;
  });
  // OSC 52: write directly to the Windows clipboard via Rust backend, bypassing WebView2 user-gesture restrictions; reject "?" queries.
  term.parser.registerOscHandler(52, (value) => {
    const text = parseOsc52(value);
    if (text !== undefined && current() && !disposed) {
      void invoke("write_clipboard_text", { text }).catch(() => {
        void navigator.clipboard.writeText(text).catch(() => {});
      });
    }
    return true;
  });
  term.parser.registerOscHandler(9, (value) => {
    const notice = parseOsc9(value);
    if (notice) notify(notice, true);
    return true;
  });
  term.parser.registerOscHandler(99, (value) => {
    const notice = osc99(value);
    if (notice) notify(notice, true);
    return true;
  });
  term.onTitleChange((title) => {
    tab.title = title.trim().slice(0, 256);
    store.changed();
  });

  function writeClipboard(text: string) {
    store.run(
      invoke("write_clipboard_text", { text }).catch(() => navigator.clipboard.writeText(text)),
    );
  }

  function pasteClipboard() {
    store.run(
      invoke<string | null>("paste_terminal_clipboard", { distro, target })
        .catch(() => navigator.clipboard.readText())
        .then((text) => {
          if (text && !disposed && store.activeTerminalId === tab.id) term.paste(text);
        }),
    );
  }

  term.attachCustomWheelEventHandler((event) => {
    if (event.ctrlKey && !event.altKey && !event.metaKey) {
      event.preventDefault();
      if (event.deltaY !== 0) store.zoomTerminal(event.deltaY < 0 ? 1 : -1);
      return false;
    }
    return true;
  });

  term.attachCustomKeyEventHandler((event) => {
    if (shouldCopySelectionOnKey(event, term.hasSelection())) {
      event.preventDefault();
      event.stopPropagation();
      if (event.type === "keydown" && !event.repeat) {
        writeClipboard(term.getSelection());
        term.clearSelection();
      }
      return false;
    }
    const action = shortcut(event, true);
    if (action) {
      // Without an xterm selection, pass Ctrl+Shift+C through to Kitty/terminal encoding below for herdr or TUIs.
      if (action !== "copy" || term.hasSelection()) {
        event.preventDefault();
        event.stopPropagation();
        if (event.type !== "keydown") return false;
        const repeatable = action === "zoom-in" || action === "zoom-out";
        if (event.repeat && !repeatable) return false;
        switch (action) {
          case "zoom-in":
            store.zoomTerminal(1);
            break;
          case "zoom-out":
            store.zoomTerminal(-1);
            break;
          case "zoom-reset":
            store.resetTerminalZoom();
            break;
          case "sidebar":
            store.toggleSidebar();
            break;
          case "copy":
            writeClipboard(term.getSelection());
            term.clearSelection();
            break;
          case "paste":
            pasteClipboard();
            break;
        }
        return false;
      }
    }
    const seq = encodeTerminalKey(event, kittyFlags(), modifyOtherKeys);
    if (seq) {
      event.preventDefault();
      event.stopPropagation();
      if (event.type === "keydown") void io.input(encoder.encode(seq));
      return false;
    }
    return true;
  });

  const onMouseDownCapture = (e: MouseEvent) => {
    if (e.button === 2 && term.hasSelection()) {
      e.preventDefault();
      e.stopImmediatePropagation();
      writeClipboard(term.getSelection());
      term.clearSelection();
      return;
    }
    if (!shouldNormalizeShiftSelection(e, term.modes.mouseTrackingMode, term.hasSelection())) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    const targetNode = e.target instanceof EventTarget ? e.target : term.element;
    targetNode?.dispatchEvent(
      new MouseEvent("mousedown", {
        bubbles: true,
        cancelable: true,
        view: e.view,
        detail: e.detail,
        screenX: e.screenX,
        screenY: e.screenY,
        clientX: e.clientX,
        clientY: e.clientY,
        ctrlKey: e.ctrlKey,
        altKey: e.altKey,
        shiftKey: false,
        metaKey: e.metaKey,
        button: e.button,
        buttons: e.buttons,
      }),
    );
  };
  const onMouseMoveCapture = (e: MouseEvent) => {
    if (shouldSuppressHoverMouseReport(e, term.modes.mouseTrackingMode, term.hasSelection())) {
      e.stopImmediatePropagation();
    }
  };
  term.element?.addEventListener("mousedown", onMouseDownCapture, true);
  term.element?.addEventListener("mousemove", onMouseMoveCapture, true);

  const size = () => ({
    cols: term.cols,
    rows: term.rows,
    xpixel: Math.max(0, Math.min(65535, Math.round(host.clientWidth))),
    ypixel: Math.max(0, Math.min(65535, Math.round(host.clientHeight))),
  });
  let lastSynced = { cols: 0, rows: 0, xpixel: 0, ypixel: 0 };
  const syncSize = () => {
    if (!id || tab.state.kind !== "live" || !current()) return;
    const next = size();
    if (
      next.cols === lastSynced.cols &&
      next.rows === lastSynced.rows &&
      next.xpixel === lastSynced.xpixel &&
      next.ypixel === lastSynced.ypixel
    )
      return;
    lastSynced = next;
    void invoke("pty_resize", { distro, pty_id: id, ...next }).catch(report);
  };
  const resize = () => {
    if (disposed || !host.clientWidth || !host.clientHeight) return;
    fit.fit();
    syncSize();
  };
  let frame = 0;
  const observer = new ResizeObserver(() => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(resize);
  });
  observer.observe(host);
  term.onResize(syncSize);
  resize();

  function exited(reason: string) {
    stopListening();
    io.dispose();
    term.options.disableStdin = true;
    term.options.cursorBlink = false;
    tab.state = { kind: "exited", reason };
    store.changed();
  }
  function onExit(event: PtyExited) {
    if (disposed || !current() || event.distro !== distro) return;
    if (!id) {
      earlyExits.set(event.pty_id, event);
    } else if (id === event.pty_id) {
      exited(
        event.signal != null
          ? store.t.terminalExitedSignal(event.signal)
          : store.t.terminalExitedCode(event.exit_code),
      );
    }
  }
  const close = (pty_id: number) => {
    if (current()) store.run(invoke("pty_close", { distro, pty_id }));
  };
  async function start() {
    const off = await listen<PtyExited>("PtyExited", (event) => onExit(event.payload));
    if (disposed || !current()) return off();
    listeners.push(off);
    const offCwd = await listen<PtyCwdChanged>("PtyCwdChanged", ({ payload }) => {
      if (disposed || !current() || payload.distro !== distro) return;
      if (!id) earlyCwd.set(payload.pty_id, payload);
      else store.ptyCwd(tab, payload);
    });
    if (disposed || !current()) return offCwd();
    listeners.push(offCwd);
    const on_data = new Channel<ArrayBuffer>();
    on_data.onmessage = (buffer) => {
      if (disposed || !current()) return;
      const bytes = new Uint8Array(buffer);
      term.write(bytes, () => io.consumed(bytes.byteLength));
    };
    const initial = size();
    const cwd = tab.cwd;
    const info = await invoke<PtyInfo>("pty_spawn", {
      distro,
      cwd: tab.defaultCwd ? null : cwd,
      remote: tab.remote ?? null,
      ...initial,
      on_data,
    });
    id = info.pty_id;
    lastSynced = initial;
    if (disposed || !current()) return close(id);
    if (tab.cwd === cwd) tab.cwd = info.cwd;
    tab.state = { kind: "live", info };
    const change = earlyCwd.get(id);
    earlyCwd.clear();
    if (change) store.ptyCwd(tab, change);
    const exit = earlyExits.get(id);
    earlyExits.clear();
    if (exit) return onExit(exit);
    io.bind(id);
    syncSize();
    store.changed();
  }
  void start().catch((error) => {
    if (!disposed && current()) exited(store.t.launchFailed(String(error)));
  });
  void import("@xterm/addon-webgl")
    .then(({ WebglAddon }) => {
      if (disposed) return;
      const gl = new WebglAddon();
      gl.onContextLoss(() => gl.dispose());
      term.loadAddon(gl);
      resize();
    })
    .catch(() => {
      // Fall back to xterm's built-in DOM renderer when WebView2 disables GPU acceleration.
    });

  return {
    term,
    setDark(isDark: boolean) {
      term.options.theme = isDark ? dark : light;
      if (colorSchemeReport && isDark !== lastDark) {
        void io.input(encoder.encode(isDark ? "\x1b[?997;1n" : "\x1b[?997;2n"));
      }
      lastDark = isDark;
    },
    setFontSize(px: number) {
      if (term.options.fontSize === px) return;
      term.options.fontSize = px;
      resize();
    },
    paste(text: string) {
      if (!disposed && text) term.paste(text);
    },
    focus() {
      resize();
      term.focus();
    },
    dispose() {
      disposed = true;
      term.element?.removeEventListener("mousedown", onMouseDownCapture, true);
      term.element?.removeEventListener("mousemove", onMouseMoveCapture, true);
      io.dispose();
      observer.disconnect();
      cancelAnimationFrame(frame);
      stopListening();
      if (id && tab.state.kind === "live") close(id);
      term.dispose();
    },
  };
}

function TerminalPane({
  store,
  tab,
  dropOver,
  handles,
}: {
  store: WorkspaceStore;
  tab: TerminalTab;
  dropOver: boolean;
  handles: RefObject<Map<number, TerminalHandle>>;
}) {
  const stage = useRef<HTMLDivElement>(null);
  const host = useRef<HTMLDivElement>(null);
  const instance = useRef<ReturnType<typeof mountTerminal> | null>(null);
  const active = store.activeTerminalId === tab.id;
  useLayoutEffect(() => {
    const mounted = mountTerminal(host.current!, store, tab);
    instance.current = mounted;
    handles.current.set(tab.id, {
      stage: stage.current!,
      paste: (text) => mounted.paste(text),
      focus: () => mounted.focus(),
    });
    return () => {
      handles.current.delete(tab.id);
      mounted.dispose();
    };
  }, [store, tab, handles]);
  useLayoutEffect(() => {
    instance.current?.setDark(store.dark);
  }, [store.dark]);
  useLayoutEffect(() => {
    instance.current?.setFontSize(store.terminalFontSize);
  }, [store.terminalFontSize]);
  useLayoutEffect(() => {
    if (active) instance.current?.focus();
  }, [active, store.terminalFocus]);
  return (
    <div
      ref={stage}
      className="terminal-stage"
      data-drop={active && dropOver ? "true" : undefined}
      hidden={!active}
      role="tabpanel"
      aria-label={tab.title || tab.cwd}
      onContextMenu={(e) => e.preventDefault()}
    >
      <div ref={host} className="terminal-host" />
      {tab.state.kind === "exited" && (
        <div className="exit-bar">
          <span>{tab.state.reason}</span>
          <button onClick={() => store.newTerminal(tab.cwd, tab)}>
            <RotateCw />
            {store.t.restart}
          </button>
          {tab.remote?.transport === "mosh" && (
            <button onClick={() => store.newTerminal(tab.cwd, tab, true)}>{store.t.reconnectViaSsh}</button>
          )}
          <button onClick={() => store.closeTerminal(tab)}>{store.t.close}</button>
        </div>
      )}
    </div>
  );
}

export default function TerminalWorkspace({ store }: { store: WorkspaceStore }) {
  const handles = useRef(new Map<number, TerminalHandle>());
  const [dropOver, setDropOver] = useState(false);
  const activeTab = store.activeTerminal;

  useEffect(() => {
    let alive = true;
    const unlisteners: UnlistenFn[] = [];
    const activeHandle = () => {
      const id = store.activeTerminalId;
      return id !== undefined ? handles.current.get(id) : undefined;
    };
    const isHit = (pos?: { x: number; y: number }) => {
      const h = activeHandle();
      return !!h && pointInRect(pos, h.stage.getBoundingClientRect());
    };
    async function bindDrop() {
      const offs = await Promise.all([
        listen<DragPayload>("tauri://drag-enter", ({ payload }) => {
          if (alive) setDropOver(isHit(payload?.position));
        }),
        listen<DragPayload>("tauri://drag-over", ({ payload }) => {
          if (alive) setDropOver(isHit(payload?.position));
        }),
        listen("tauri://drag-leave", () => {
          if (alive) setDropOver(false);
        }),
        listen<DragPayload>("tauri://drag-drop", ({ payload }) => {
          if (!alive) return;
          setDropOver(false);
          const paths = payload?.paths;
          const handle = activeHandle();
          if (!paths?.length || !handle || !store.ready) return;
          if (!pointInRect(payload?.position, handle.stage.getBoundingClientRect())) return;
          const distro = store.ready.distro;
          const target = store.space.target;
          store.run(
            invoke<string | null>("prepare_terminal_drop", { distro, target, paths }).then((text) => {
              if (text && alive) {
                handle.paste(text);
                handle.focus();
              }
            }),
          );
        }),
      ]);
      if (!alive) {
        for (const off of offs) void Promise.resolve(off());
      } else {
        unlisteners.push(...offs);
      }
    }
    void bindDrop().catch(() => {});
    return () => {
      alive = false;
      for (const off of unlisteners.splice(0)) void Promise.resolve(off());
    };
  }, [store]);

  return (
    <main className="terminal-workspace" aria-label={store.t.wslTerminal}>
      {activeTab && !store.space.followFocus && activeTab.cwd !== store.root && (
        <div className="cwd-bar">
          <FolderOpen />
          <span className="file-path" title={activeTab.cwd}>
            {activeTab.cwd}
          </span>
          <button
            title={store.t.setAsCurrentProjectRoot}
            aria-label={store.t.setAsCurrentProjectRoot}
            onClick={() => store.run(store.navigate(activeTab.cwd))}
          >
            <FolderRoot />
            <span>{store.t.setAsProjectRoot}</span>
          </button>
          <button
            title={store.t.newProjectSpaceHere}
            aria-label={store.t.newProjectSpaceHere}
            onClick={() => store.createSpace(activeTab.cwd, basename(activeTab.cwd), store.space.remote)}
          >
            <FolderPlus />
            <span>{store.t.newProjectSpaceHere}</span>
          </button>
        </div>
      )}
      {store.spaces.flatMap((space) =>
        space.terminals.map((tab) => (
          <TerminalPane key={tab.id} store={store} tab={tab} dropOver={dropOver} handles={handles} />
        )),
      )}
      {!store.terminals.length && (
        <div className="empty">
          <button onClick={() => store.newTerminal()}>
            <SquareTerminal />
            {store.t.startTerminal}
          </button>
        </div>
      )}
    </main>
  );
}

import test from "node:test";
import assert from "node:assert/strict";
import { Text } from "@codemirror/state";
import {
  WorkspaceStore,
  isLocalServiceUrl,
  normalizeLocalServiceUrl,
  oscDirectory,
  servicePreviewLabel,
  startupDistro,
  imageURL,
  projectTree,
  watchDirs,
  previewKind,
  paneWidths,
} from "./workspaceStore.ts";
import {
  binaryBytes,
  createOsc99Parser,
  createTransport,
  encodeTerminalKey,
  modifiedEnter,
  parseOsc52,
  parseOsc9,
  shortcut,
  shouldCopySelectionOnKey,
  shouldNormalizeShiftSelection,
  shouldSuppressHoverMouseReport,
} from "../terminal/transport.ts";
import { parseUnifiedDiff } from "../diff/parseDiff.ts";

test("auto-connect selects only running non-system distros", () => {
  const stopped = { name: "Debian", running: false };
  const system = { name: "docker-desktop", running: true, is_system_distro: true };
  const a = { name: "A", running: true };
  const b = { name: "B", running: true, is_default: true };
  assert.equal(startupDistro([stopped, system], "Debian"), undefined);
  assert.equal(startupDistro([stopped, a, b], "Debian"), b);
  assert.equal(startupDistro([b, a], "A"), a);
  assert.equal(startupDistro([system, a], null), a);
});

test("tree projection preserves order and depth and skips collapsed subtrees", () => {
  const dir = { path: "/r/lib", kind: "symlink_directory" };
  const main = { path: "/r/main.ts", kind: "file" };
  const leaf = { path: "/r/lib/f", kind: "file" };
  const cache = new Map([
    ["/r", { status: "loaded", entries: [dir, main] }],
    [dir.path, { status: "loaded", entries: [leaf] }],
  ]);
  assert.deepEqual(
    projectTree("/r", cache, new Set()).map((r) => r.path),
    [dir.path, main.path],
  );
  assert.deepEqual(
    projectTree("/r", cache, new Set([dir.path])).map((r) => [r.path, r.depth]),
    [
      [dir.path, 0],
      [leaf.path, 1],
      [main.path, 0],
    ],
  );
});

test("watch list deduplicates, keeps root and tab parents, and caps at 256", () => {
  const expanded = new Set(Array.from({ length: 300 }, (_, i) => "/r/" + i));
  const dirs = watchDirs("/r", expanded, ["/r/x", "/other/a", "/other/b"]);
  assert.equal(dirs.length, 256);
  assert.equal(new Set(dirs).size, 256);
  assert.deepEqual(dirs.slice(0, 3), ["/r", "/other", "/r/0"]);
  assert.deepEqual(watchDirs("/r", expanded, ["/r/x", "/other/a"], ["/background/tab"]), dirs);
});

test("Markdown relative and root-relative image URLs stay under the active token", () => {
  const base = "http://127.0.0.1:30875/preview/token";
  const url = base + "/pages/index.md";
  assert.equal(imageURL("./a.png", url), base + "/pages/a.png");
  assert.equal(imageURL("../b.svg", url), base + "/b.svg");
  assert.equal(imageURL("/assets/c.png", url), base + "/assets/c.png");
  for (const src of [
    "../../escape",
    "/%2e%2e/secret",
    "//evil.org/a.png",
    "javascript:foo",
    "https://evil.org",
  ])
    assert.equal(imageURL(src, url), "");
  assert.deepEqual(["a.MDX", "a.htm", "a.SVG", "a.avif", "a.gif", "a.toml"].map(previewKind), [
    "markdown",
    "html",
    "svg",
    "image",
    "image",
    undefined,
  ]);
});

test("nanosecond precision, clean tab reload, and dirty tab conflict", async () => {
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: () => null, setItem() {} },
  });
  const file = {
    path: "/file",
    kind: "file",
    status: "utf8",
    size: 1,
    mtime_ns: "1818288000123456789",
    line_ending: "lf",
    content: "a",
  };
  let write;
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async (cmd, { request }) => {
        if (cmd === "connect_distro") return { default_root: "/" };
        if (request.op === "list_dir") return { entries: [] };
        if (request.op === "read_text_file") return { result: "text_loaded", ...file };
        if (request.op === "stat_path") return { result: "stat", entry: { ...file } };
        if (request.op === "write_text_file") {
          write = request;
          return { result: "text_written", mtime_ns: "1818288000123456792", size: 1 };
        }
        return { result: "ack" };
      },
    },
  };
  const store = new WorkspaceStore();
  await store.connect({ name: "U" }, false);
  await store.select(file);
  const tab = store.active;
  file.mtime_ns = "1818288000123456790";
  file.content = "b";
  await store.inspect(tab);
  assert.equal(tab.text.toString(), "b");
  assert.equal(tab.rev, 1);
  store.edit(tab, Text.of(["c"]));
  file.mtime_ns = "1818288000123456791";
  await store.inspect(tab);
  assert.equal(tab.text.toString(), "c");
  assert.equal(tab.hasDiskConflict, true);
  await store.save(tab);
  assert.equal(store.conflict, tab);
  assert.equal(write, undefined);
  await store.save(tab, "force");
  assert.equal(write.expected_mtime_ns, "1818288000123456790");
  assert.equal(write.force_overwrite, true);
  assert.equal(tab.isDirty, false);
});

test("creates first terminal only after connect, keeps other tabs on new/switch/close/restart", async () => {
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (name) =>
        name === "spaces:Ubuntu2"
          ? JSON.stringify({ spaces: [{ rootPath: "/saved", name: "saved" }], activeIndex: 0 })
          : null,
      setItem() {},
    },
  });
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async (cmd, args) => {
        if (cmd === "connect_distro") {
          assert.equal(args.allow_boot, false);
          return { default_root: "/workspace" };
        }
        if (args.request.op === "stat_path") return { result: "stat", entry: { kind: "directory" } };
        if (args.request.op === "list_dir") return { result: "dir_list", entries: [] };
        return { result: "ack" };
      },
    },
  };
  const store = new WorkspaceStore();
  store.newTerminal();
  assert.equal(store.terminals.length, 0);
  await store.connect({ name: "Ubuntu2", running: true }, false);
  const [first] = store.terminals;
  assert.equal(first.cwd, "/saved");
  assert.equal(store.activeTerminalId, first.id);
  store.space.selected = { path: "/saved/src/main.ts", kind: "file" };
  store.newTerminal();
  assert.equal(store.terminals.length, 1);
  const second = store.terminals[0];
  assert.equal(second.cwd, "/saved/src");
  assert.notEqual(second.id, first.id);
  second.state = { kind: "exited", reason: "Terminal exited" };
  store.newTerminal(second.cwd, second);
  assert.equal(store.terminals.length, 1);
  assert.notEqual(store.activeTerminalId, second.id);
  assert.equal(store.terminals[0].state.kind, "starting");
  const switching = store.connect({ name: "Debian", running: true }, false);
  assert.match(store.question.detail, /1 terminal session/);
  store.question.answer("yes");
  await switching;
  assert.equal(store.terminals.length, 1);
  assert.equal(store.terminals[0].cwd, "/workspace");
});

test("inspector opens with file, keeps docs when collapsed, and leaves terminal intact when closing last file", async () => {
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: () => null, setItem() {} },
  });
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async (cmd, { request }) =>
        cmd === "connect_distro"
          ? { default_root: "/" }
          : request.op === "list_dir"
            ? { entries: [] }
            : request.op === "read_text_file"
              ? { result: "text_loaded", status: "utf8", content: "ok", line_ending: "lf" }
              : { result: "ack" },
    },
  };
  const store = new WorkspaceStore();
  await store.connect({ name: "U" }, false);
  store.newTerminal();
  const [terminal] = store.terminals;
  const file = { path: "/src/test", kind: "file" };
  assert.equal(store.inspectorOpen, false);
  await store.select(file);
  assert.equal(store.inspectorOpen, true);
  const tab = store.active;
  store.toggleInspector();
  assert.equal(store.inspectorOpen, false);
  await store.select(file);
  assert.equal(store.active, tab);
  assert.equal(store.inspectorOpen, true);
  await store.close(tab);
  assert.equal(store.inspectorOpen, false);
  assert.equal(store.terminals[0], terminal);
});

test("3-pane layout reserves at least 240px for terminal down to 800px and returns width when collapsed", () => {
  for (const width of [800, 980, 1500]) {
    for (const sidebar of [10, 240, 900, null]) {
      for (const inspector of [100, 500, 1400, null]) {
        const { tree, dock } = paneWidths(width, sidebar, inspector);
        assert(sidebar === null ? tree === 0 : tree >= 180);
        assert(inspector === null ? dock === 0 : dock >= 300);
        assert(width - tree - dock >= 240);
      }
    }
  }
});

test("terminal preserves regular Ctrl chords and intercepts only designated host shortcuts", () => {
  for (const key of "wscdbtv") assert.equal(shortcut({ ctrlKey: true, key }, true), undefined);
  for (const key of "TW") {
    assert.equal(shortcut({ ctrlKey: true, shiftKey: true, key }, true), undefined);
    assert.equal(shortcut({ ctrlKey: true, shiftKey: true, key }, false), undefined);
  }
  assert.equal(shortcut({ ctrlKey: true, key: "s" }, false), "save");
  assert.equal(shortcut({ ctrlKey: true, key: "w" }, false), "close-file");
  for (const [key, action] of Object.entries({
    B: "sidebar",
    C: "copy",
    V: "paste",
  })) {
    const event = { ctrlKey: true, shiftKey: true, key };
    assert.equal(shortcut(event, true), action);
    assert.equal(shortcut(event, false), key === "B" ? action : undefined);
    assert.equal(shortcut({ ...event, isComposing: true }, true), undefined);
    assert.equal(shortcut({ ...event, altKey: true }, true), undefined);
  }
  const base = { ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, isComposing: false };
  assert.equal(modifiedEnter({ ...base, key: "Enter" }), undefined);
  assert.equal(modifiedEnter({ ...base, shiftKey: true, key: "Enter" }), "\x1b[13;2u");
  assert.equal(modifiedEnter({ ...base, altKey: true, key: "Enter" }), "\x1b[13;3u");
  assert.equal(modifiedEnter({ ...base, ctrlKey: true, key: "Enter" }), "\x1b[13;5u");
  assert.equal(modifiedEnter({ ...base, shiftKey: true, key: "Enter" }, 1, 2), "\x1b[13;2u");
  assert.equal(modifiedEnter({ ...base, shiftKey: true, key: "Enter" }, 0, 2), "\x1b[27;2;13~");
  assert.equal(modifiedEnter({ ...base, shiftKey: true, isComposing: true, key: "Enter" }), undefined);
  assert.equal(modifiedEnter({ ...base, shiftKey: true, keyCode: 229, key: "Enter" }), undefined);
});

test("normalizes Shift+left-click without mouse tracking or selection while preserving tracking bypass and selection extension", () => {
  const shiftLeft = { button: 0, shiftKey: true, ctrlKey: false, metaKey: false };
  // Shift+left drag without selection in mosh / plain shell: strip shiftKey so selection starts normally
  assert.equal(shouldNormalizeShiftSelection(shiftLeft, "none", false), true);
  // With existing selection: keep Shift+click to extend selection
  assert.equal(shouldNormalizeShiftSelection(shiftLeft, "none", true), false);
  // With mouse tracking enabled (herdr / tmux mouse on): keep shiftKey for xterm native force-selection
  for (const mode of ["x10", "vt200", "drag", "any"]) {
    assert.equal(shouldNormalizeShiftSelection(shiftLeft, mode, false), false);
  }
  // Do not rewrite plain left-click, right-click, or Ctrl/Meta combinations
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, shiftKey: false }, "none", false), false);
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, button: 2 }, "none", false), false);
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, ctrlKey: true }, "none", false), false);
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, metaKey: true }, "none", false), false);

  // ?1003h (any) hover suppression: intercept only with no button held and an active selection
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "any", true), true);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 1 }, "any", true), false);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "any", false), false);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "drag", true), false);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "none", true), false);

  // Copy on both Ctrl+C and Ctrl+Shift+C when selection exists; pass through when no selection
  const ctrlC = { ctrlKey: true, shiftKey: false, altKey: false, metaKey: false, isComposing: false, key: "c" };
  assert.equal(shouldCopySelectionOnKey(ctrlC, true), true);
  assert.equal(shouldCopySelectionOnKey({ ...ctrlC, shiftKey: true, key: "C" }, true), true);
  assert.equal(shouldCopySelectionOnKey(ctrlC, false), false);
  assert.equal(shouldCopySelectionOnKey({ ...ctrlC, altKey: true }, true), false);
});

test("only Markdown defaults to split view; HTML, SVG, and images default to preview", async () => {
  const { connect } = spacesFixture();
  const s = await connect();
  await s.select({ path: "/workspace/readme.md", kind: "file" });
  assert.equal(s.active.mode, "split");
  await s.select({ path: "/workspace/page.html", kind: "file" });
  assert.equal(s.active.mode, "preview");
  await s.select({ path: "/workspace/icon.svg", kind: "file" });
  assert.equal(s.active.mode, "preview");
  await s.select({ path: "/workspace/photo.png", kind: "file" });
  assert.equal(s.active.mode, "preview");
  await s.select({ path: "/workspace/app.ts", kind: "file" });
  assert.equal(s.active.mode, "edit");
});

test("从文件树打开二进制和超出编辑上限的视频直接预览，普通二进制文件不进入播放器", async () => {
  const binary = { result: "text_loaded", status: "binary", size: 62581, mtime_ns: "1" };
  const large = { result: "text_loaded", status: "too_large", size: 40609466, limit_bytes: 5242880, mtime_ns: "2" };
  const { connect } = spacesFixture({
    "/workspace/示例.MP4": large,
    "/workspace/clip.webm": binary,
    "/workspace/clip.mp4.bin": binary,
  });
  const store = await connect();
  for (const path of ["/workspace/示例.MP4", "/workspace/clip.webm"]) {
    await store.select({ path, kind: "file" });
    assert.equal(store.active.path, path);
    assert.equal(store.active.preview, "video");
    assert.equal(store.active.mode, "preview");
  }
  await store.select({ path: "/workspace/clip.mp4.bin", kind: "file" });
  assert.equal(store.active.preview, undefined);
  assert.equal(store.active.mode, "edit");
});

test("initial output replenishes credit after bind, batches ACKs by threshold and timer, and stops on dispose", async () => {
  const acks = [];
  const io = createTransport(
    async () => {},
    async (id, n) => {
      acks.push([id, n]);
    },
    assert.fail,
  );
  io.consumed(200);
  io.consumed(300);
  assert.deepEqual(acks, []);
  io.bind(7);
  assert.deepEqual(acks, [[7, 500]]);
  io.consumed(16000);
  io.consumed(17000);
  io.consumed(22);
  await new Promise((r) => setTimeout(r, 40));
  io.consumed(99);
  io.dispose();
  io.consumed(65536);
  await new Promise((r) => setTimeout(r, 40));
  assert.deepEqual(acks, [
    [7, 500],
    [7, 33000],
    [7, 22],
  ]);
});

test("large pastes chunk serially at 64 KiB without losing binary or UTF-8 bytes", async () => {
  const chunks = [];
  let busy = false;
  const io = createTransport(
    async (id, bytes) => {
      assert.equal(id, 42);
      assert(!busy);
      busy = true;
      await new Promise((r) => setImmediate(r));
      chunks.push(bytes);
      busy = false;
    },
    async () => {},
    assert.fail,
  );
  io.input(new Uint8Array());
  const utf8 = new TextEncoder().encode("\u{20AC}".repeat(44000));
  io.input(utf8);
  io.bind(42);
  await io.input(binaryBytes("\0\xff\x03"));
  assert.deepEqual(
    chunks.map((c) => c.length),
    [65536, 65536, 928, 3],
  );
  assert.deepEqual(Buffer.concat(chunks), Buffer.concat([utf8, new Uint8Array([0, 255, 3])]));
  io.dispose();
  await io.input(new Uint8Array([1]));
  assert.equal(chunks.length, 4);
});

function spacesFixture(files = {}) {
  const saved = new Map(),
    calls = [];
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: (key) => saved.get(key) ?? null, setItem: (key, value) => saved.set(key, value) },
  });
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async (cmd, args) => {
        if (cmd === "connect_distro")
          return { default_root: "/workspace", home: "/home/dev" };
        const r = args.request;
        calls.push(r);
        if (r.op === "stat_path") return { entry: { path: r.path, kind: "directory" } };
        if (r.op === "list_dir")
          return { entries: [{ path: r.path + "/src", name: "src", kind: "directory" }] };
        if (r.op === "read_text_file")
          return files[r.path] ?? { status: "utf8", content: r.path, line_ending: "lf", size: 2, mtime_ns: "1" };
        return { result: "ack" };
      },
    },
  };
  return {
    saved,
    calls,
    connect: async () => {
      const store = new WorkspaceStore();
      await store.connect({ name: "Ubuntu2" }, false);
      return store;
    },
  };
}

test("spaces persist per distro, start lazily on first activation, and stay closed when emptied manually", async () => {
  const { saved, connect } = spacesFixture();
  saved.set("spaces:Ubuntu2", "[broken");
  const store = await connect();
  const a = store.space;
  assert.equal(a.rootPath, "/workspace");
  assert.equal(a.terminals.length, 1);
  store.createSpace("/other", "Tools");
  const b = store.space;
  assert.equal(b.terminals[0].cwd, "/other");
  const rename = store.renameSpace();
  store.question.answer("Toolchain");
  await rename;
  assert.equal(b.name, "Toolchain");
  assert.deepEqual(JSON.parse(saved.get("spaces:Ubuntu2")), {
    spaces: [
      { rootPath: "/workspace", name: "workspace" },
      { rootPath: "/other", name: "Toolchain" },
    ],
    activeIndex: 1,
  });
  const restored = await connect();
  assert.equal(restored.space.name, "Toolchain");
  const [one, two] = restored.spaces;
  assert.deepEqual([one.terminals.length, two.terminals.length], [0, 1]);
  restored.switchSpace(one);
  const first = one.terminals[0];
  restored.closeTerminal(first);
  restored.switchSpace(two);
  restored.switchSpace(one);
  assert.equal(one.terminals.length, 0);
  await restored.closeSpace();
  assert.equal(restored.space, two);
  await restored.closeSpace();
  assert.equal(restored.spaces.length, 1);
});

test("spaces isolate tree, tabs, terminal, and inspector while keeping background tab parents watched and close cancellable", async () => {
  const { connect, calls } = spacesFixture();
  const s = await connect(),
    a = s.space;
  await s.select({ path: "/workspace/src", kind: "directory" });
  await s.select({ path: "/workspace/src/lib/a.rs", kind: "file" });
  const doc = s.active,
    term = s.terminals[0];
  s.edit(doc, Text.of(["unsaved"]));
  s.toggleInspector();
  s.createSpace("/other", "B");
  assert(!s.active);
  assert.equal(s.space.expandedDirs.size, 0);
  assert.deepEqual(calls.filter((r) => r.op === "sync_watches").at(-1).dirs, ["/other", "/workspace/src/lib"]);
  await s.select({ path: "/workspace/src/lib/a.rs", kind: "file" });
  assert.notEqual(s.active, doc);
  assert(s.inspectorOpen);
  s.switchSpace(a);
  assert.equal(s.active, doc);
  assert.equal(doc.text.toString(), "unsaved");
  assert.equal(s.terminals[0], term);
  assert(!s.inspectorOpen);
  assert(a.expandedDirs.has("/workspace/src"));
  const cancelled = s.closeSpace();
  s.question.answer();
  await cancelled;
  assert.equal(s.space, a);
  const closed = s.closeSpace();
  s.question.answer("yes");
  await closed;
  assert(!s.tabs.includes(doc));
  assert.equal(s.spaces.length, 1);
});

test("late file responses for a background space write back only to the originating space", async () => {
  const { connect } = spacesFixture();
  const s = await connect(),
    a = s.space;
  const open = s.select({ path: "/workspace/x", kind: "file" });
  s.createSpace("/tmp", "B");
  await open;
  assert.equal(s.active, undefined);
  assert.equal(a.tabs[0].path, "/workspace/x");
  assert.equal(s.space.rows[0].path, "/tmp/src");
});

test("live cwd updates follow active project by default, stay terminal-only when locked, and support manual navigation", async () => {
  const { connect } = spacesFixture();
  const s = await connect(),
    a = s.space,
    t = s.terminals[0];
  t.state = { kind: "live", info: { pty_id: 42, cwd: t.cwd, shell: "/bin/bash" } };
  const e = { distro: "Ubuntu2", event: "pty_cwd_changed", pty_id: 42, cwd: "/tmp/demo" };
  s.ptyCwd(t, { ...e, pty_id: 12 });
  s.ptyCwd(t, { ...e, distro: "x" });
  assert.equal(t.cwd, "/workspace");
  assert.equal(s.root, "/workspace");
  // Following enabled by default: terminal cwd change updates project root automatically
  s.ptyCwd(t, e);
  assert.equal(t.cwd, "/tmp/demo");
  assert.equal(s.root, "/tmp/demo");
  // Follow locked: terminal cwd changes no longer update project root
  s.toggleFollowFocus();
  assert.equal(s.space.followFocus, false);
  s.ptyCwd(t, { ...e, cwd: "/tmp/next" });
  assert.equal(t.cwd, "/tmp/next");
  assert.equal(s.root, "/tmp/demo");
  await s.navigate(t.cwd);
  assert.equal(s.root, "/tmp/next");
  s.createSpace("/tmp/sub");
  assert.equal(s.root, "/tmp/sub");
  // Background space terminal cwd changes do not affect active or locked spaces
  s.ptyCwd(t, { ...e, cwd: "/tmp/third" });
  assert.equal(a.rootPath, "/tmp/next");
  assert.equal(t.cwd, "/tmp/third");
  assert.equal(s.terminals[0].cwd, "/tmp/sub");
  assert.equal(oscDirectory("file://ubuntu/tmp/a%20b/caf%C3%A9"), "/tmp/a b/caf\u{00E9}");
  for (const bad of ["https://example.com/foo", "file:///bad%00path", "file:///bad%zz", "relative"])
    assert.equal(oscDirectory(bad), undefined);
});

const settle = () => new Promise((resolve) => setImmediate(resolve));
function remoteFixture() {
  const base = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const invoke = ipc.invoke;
  const trace = [];
  const api = {
    ...base,
    trace,
    connectRemote: async () => ({ default_root: "/srv/app", home: "/home/r" }),
    attempts: () => trace.filter((c) => c.cmd === "connect_remote").length,
  };
  ipc.invoke = async (cmd, args) => {
    trace.push({ cmd, ...args });
    if (cmd === "connect_remote") return api.connectRemote(args);
    if (cmd === "disconnect_remote" || cmd === "open_terminal") return;
    if (args.request?.op === "stat_path" && args.request.path.endsWith(".html"))
      return { result: "stat", entry: { kind: "file", size: 2, mtime_ns: "1" } };
    if (args.request?.op === "list_ssh_hosts")
      return { result: "ssh_hosts", hosts: [], mosh_available: true };
    return invoke(cmd, args);
  };
  return api;
}
test("目录树默认显示点文件和点目录，手动隐藏后仍能浏览普通文件", async () => {
  const { connect } = remoteFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const invoke = ipc.invoke;
  ipc.invoke = async (cmd, args) => {
    const r = args.request;
    if (cmd !== "helper_request" || r?.op !== "list_dir") return invoke(cmd, args);
    const names = r.path.endsWith("/.config") ? [".local.json"] : [".config", ".env", "README.md"];
    const entries = names.map((name) => ({
      name, path: r.path + "/" + name, kind: name === ".config" ? "directory" : "file",
      is_hidden: name !== "README.md", size: 0, mtime_ns: "1", readonly: false, symlink_target: null,
    }));
    return { result: "dir_list", entries: entries.filter((e) => r.include_hidden || !e.is_hidden) };
  };
  const store = await connect();
  const names = () => store.space.rows.map((r) => r.entry?.name);
  await settle();
  assert.deepEqual(names(), [".config", ".env", "README.md"]);
  await store.select(store.space.rows[0].entry);
  assert.deepEqual(names(), [".config", ".local.json", ".env", "README.md"]);
  store.space.showHidden = false;
  await store.refresh();
  assert.deepEqual(names(), ["README.md"]);

  store.createRemote("home", "mosh", "/srv");
  await settle();
  assert.deepEqual(names(), [".config", ".env", "README.md"]);
});

test("Herdr focus events follow the file tree per target, pause when locked, sync on unlock, and keep open tabs", async () => {
  const { connect } = remoteFixture();
  const s = await connect();
  await s.select({ path: "/workspace/x", kind: "file" });
  assert.equal(s.tabs.length, 1);

  // Local Herdr workspace switch -> updates right file tree and preserves editor tabs
  s.onHerdrFocus({
    distro: "Ubuntu2",
    event: "herdr_focus_changed",
    cwd: "/tmp/demo",
    workspace_label: "demo",
  });
  assert.equal(s.root, "/tmp/demo");
  assert.equal(s.tabs.length, 1);

  // Remote Herdr events do not interfere with the local space
  s.onHerdrFocus({
    distro: "ssh://Ubuntu2/home",
    event: "herdr_focus_changed",
    cwd: "/srv/remote-proj",
    workspace_label: "remote-proj",
  });
  assert.equal(s.root, "/tmp/demo");

  // Ignore new focus while locked; sync immediately to latest focus when unlocked
  s.toggleFollowFocus();
  s.onHerdrFocus({
    distro: "Ubuntu2",
    event: "herdr_focus_changed",
    cwd: "/tmp/locked-target",
    workspace_label: "locked-target",
  });
  assert.equal(s.root, "/tmp/demo");
  s.toggleFollowFocus();
  assert.equal(s.root, "/tmp/locked-target");

  // Connecting to a remote space applies its cached Herdr focused directory
  s.createRemote("home", "mosh");
  await settle();
  assert.equal(s.space.target, "ssh://Ubuntu2/home");
  assert.equal(s.root, "/srv/remote-proj");
});
test("remote targets reject options, invalid usernames, and overly long aliases", async () => {
  const f = remoteFixture(),
    s = await f.connect();
  for (const host of [
    "",
    " -p ",
    "-oProxyCommand=bad",
    "user@-h",
    "@x",
    "v@",
    "a@@h",
    "x/y",
    "a b",
    "a?",
    "a".repeat(129),
  ]) {
    assert.throws(() => s.createRemote(host, "ssh"));
  }
  assert.equal(f.attempts(), 0);
  assert.equal(s.spaces.length, 1);
});
test("mixed spaces persist, restore local terminal on restart, connect remote on first click, and follow remote default root", async () => {
  const f = remoteFixture(),
    s = await f.connect();
  s.createRemote(" dev@host.test ", "mosh", "", "Dev");
  assert.equal(s.activeTerminal.defaultCwd, true);
  await settle();
  assert.equal(s.root, "/srv/app");
  assert.equal(s.activeTerminal.cwd, s.root);
  const snapshot = JSON.parse(f.saved.get("spaces:Ubuntu2"));
  assert.deepEqual(snapshot.spaces[1], {
    name: "Dev",
    rootPath: "/srv/app",
    remote: { host: "dev@host.test", transport: "mosh" },
  });
  assert.equal(snapshot.activeIndex, 1);
  const restored = await f.connect();
  const [local, remote] = restored.spaces;
  assert.equal(restored.space, local);
  assert.equal(remote.terminals.length, 0);
  assert.equal(f.attempts(), 1);
  restored.switchSpace(remote);
  await settle();
  assert.equal(f.attempts(), 2);
  assert.equal(remote.terminals.length, 1);
  assert.equal(restored.space.target, "ssh://Ubuntu2/dev@host.test");
  await restored.listSshHosts();
  assert.equal(f.trace.at(-1).distro, "Ubuntu2");
  await restored.externalTerminal();
  assert.deepEqual(f.trace.at(-1).remote, remote.remote);
  assert.equal(f.trace.at(-1).distro, "Ubuntu2");
  await assert.rejects(restored.reveal("/file"), /UNC/);
});
test("connect failure and disconnect preserve terminal and dirty files without auto-reconnecting", async () => {
  const f = remoteFixture(),
    s = await f.connect();
  let rejectDial;
  f.connectRemote = () =>
    new Promise((_, reject) => {
      rejectDial = reject;
    });
  s.createRemote("home", "mosh", "/src");
  const terminal = s.activeTerminal;
  terminal.state = { kind: "live", info: { pty_id: 5 } };
  await s.connectRemote();
  assert.equal(s.connection.kind, "connecting");
  rejectDial("Permission denied (publickey)");
  await settle();
  assert.match(s.connection.reason, /publickey/);
  await s.refresh();
  assert.equal(f.attempts(), 1);
  f.connectRemote = async () => ({ default_root: "/root" });
  await s.connectRemote();
  assert.equal(s.activeTerminal, terminal);
  assert.equal(s.root, "/src");
  await s.select({ path: "/src/test", kind: "file" });
  const file = s.active;
  s.edit(file, Text.of(["edited"]));
  s.onDisconnected(s.space.target);
  await s.inspect(file);
  await s.refresh();
  s.onFsChanged({ distro: s.space.target, dirs: ["/src"], paths: [] });
  await assert.rejects(s.save(file), /Remote directory is not connected/);
  assert.equal(file.isDirty, true);
  assert.equal(s.activeTerminal, terminal);
  assert.equal(f.attempts(), 2);
  s.switchSpace(s.spaces[0]);
  s.switchSpace(s.spaces[1]);
  await settle();
  assert.equal(f.attempts(), 3);
  assert.equal(s.activeTerminal, terminal);
});
test("same path across hosts scopes edits, saves, renames, bookmarks, and FsChanged to the event target", async () => {
  const f = remoteFixture(),
    s = await f.connect();
  const file = { path: "/workspace/a.html", name: "a.html", kind: "file" };
  await s.select(file);
  const local = s.active;
  s.star("/workspace");
  s.createRemote("home", "ssh", "/workspace");
  await settle();
  assert.equal(s.activeTerminal.remote.tmux_session, null);
  assert.deepEqual(s.stars, []);
  await s.select(file);
  const remote = s.active;
  const target = s.space.target;
  s.switchSpace(s.spaces[0]);
  await settle();
  assert.deepEqual(s.stars, ["/workspace"]);
  f.trace.length = 0;
  s.onFsChanged({ distro: target, dirs: ["/workspace"], paths: ["/workspace/a.css"] });
  await settle();
  assert.equal(remote.rev, 1);
  assert.equal(local.rev, 0);
  assert.deepEqual(
    f.trace.map((c) => [c.distro, c.request.op]),
    [[target, "stat_path"]],
  );
  s.edit(remote, Text.of(["remote"]));
  await s.save(remote);
  assert.equal(f.trace.at(-1).distro, target);
  s.switchSpace(s.spaces[1]);
  const rename = s.rename(file);
  s.question.answer("new.html");
  await rename;
  assert.equal(remote.path, "/workspace/new.html");
  assert.equal(local.path, "/workspace/a.html");
});
test("reuses file connection per host, isolates tmux sessions per space, and disconnects only on closing the last space", async () => {
  const f = remoteFixture(),
    s = await f.connect();
  s.createRemote("home", "mosh");
  await settle();
  const first = s.space;
  assert.equal(s.activeTerminal.remote.tmux_session, "home");
  s.createRemote("home", "mosh", "/other");
  assert.equal(s.activeTerminal.remote.tmux_session, "home-2");
  s.newTerminal("/tmp", s.activeTerminal);
  s.newTerminal("/tmp", s.activeTerminal, true);
  assert.deepEqual(s.activeTerminal.remote, { host: "home", transport: "ssh", tmux_session: "home-2" });
  s.createRemote("home", "mosh", "/third");
  assert.equal(s.activeTerminal.remote.tmux_session, "home-3");
  assert.equal(f.attempts(), 1);
  for (const n of [0, 0, 1]) {
    const pending = s.closeSpace();
    s.question.answer("close");
    await pending;
    assert.equal(f.trace.filter((c) => c.cmd === "disconnect_remote").length, n);
  }
  assert.equal(s.space, s.spaces[0]);
  const host = "x".repeat(128);
  s.createRemote(host, "mosh");
  s.createRemote(host, "mosh", "/two");
  assert.equal(s.activeTerminal.remote.tmux_session, "x".repeat(62) + "-2");
});

test("Git diff parser counts added/removed lines accurately and aligns side-by-side rows", () => {
  const sample = [
    "diff --git a/a.ts b/a.ts",
    "index 111..222 100644",
    "--- a/a.ts",
    "+++ b/a.ts",
    "@@ -10,4 +10,5 @@ export function demo() {",
    " const a = 1;",
    "-const b = 2;",
    "+const b = 20;",
    "+const c = 30;",
    " return a + b;",
  ].join("\n");
  const parsed = parseUnifiedDiff(sample);
  assert.equal(parsed.added, 2);
  assert.equal(parsed.removed, 1);
  assert.equal(parsed.lines[0].kind, "hunk");
  assert.equal(parsed.split.length, 5);
  assert.equal(parsed.split[2].left?.text, "const b = 2;");
  assert.equal(parsed.split[2].right?.text, "const b = 20;");
  assert.equal(parsed.split[3].left, undefined);
  assert.equal(parsed.split[3].right?.text, "const c = 30;");
});

test("Git changes view loads status, reuses Diff tabs, and isolates them from editor tabs", async () => {
  const base = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const orig = ipc.invoke;
  let diffCalls = 0;
  ipc.invoke = async (cmd, args) => {
    if (cmd === "helper_request" && args.request?.op === "git_status") {
      return {
        result: "git_status",
        is_repo: true,
        repo_root: "/workspace",
        branch: "main",
        truncated: false,
        entries: [
          {
            path: "/workspace/x",
            rel_path: "x",
            index_status: " ",
            worktree_status: "M",
            old_rel_path: null,
          },
        ],
      };
    }
    if (cmd === "helper_request" && args.request?.op === "git_diff") {
      diffCalls++;
      return {
        result: "git_diff",
        diff: "@@ -1 +1 @@\n-old\n+new\n",
        is_binary: false,
        truncated: false,
      };
    }
    return orig(cmd, args);
  };
  const s = await base.connect();
  s.setSidebarView("git");
  await settle();
  assert.equal(s.space.sidebarView, "git");
  assert.equal(s.space.gitStatus?.branch, "main");
  await s.select({ path: "/workspace/x", kind: "file" });
  assert.equal(s.tabs.length, 1);
  await s.openDiffForFile("/workspace/x");
  assert.equal(s.tabs.length, 2);
  assert.equal(s.active.diff?.relPath, "x");
  assert.equal(s.active.diff?.diff.includes("+new"), true);
  // Reopening diff for the same file reuses and refreshes the existing tab
  await s.openDiffForFile("/workspace/x");
  assert.equal(s.tabs.length, 2);
  assert.equal(diffCalls, 2);
});

test("OSC 52/9/99 parsing decodes UTF-8 and rejects clipboard read queries and progress noise", () => {
  const b64 = Buffer.from("caf\u{00E9} herdr \u{1F680}", "utf8").toString("base64");
  assert.equal(parseOsc52("c;" + b64), "caf\u{00E9} herdr \u{1F680}");
  assert.equal(parseOsc52(";" + b64.slice(0, 6) + "\n" + b64.slice(6)), "caf\u{00E9} herdr \u{1F680}");
  assert.equal(parseOsc52("cp;" + b64), "caf\u{00E9} herdr \u{1F680}");
  assert.equal(parseOsc52("c;?"), undefined);
  assert.equal(parseOsc52("c;"), undefined);
  assert.equal(parseOsc52("bad;" + b64), undefined);
  assert.equal(parseOsc52("no-semicolon"), undefined);

  assert.deepEqual(parseOsc9("Agent finished"), { title: "Lightty", body: "Agent finished" });
  assert.equal(parseOsc9("4;1;50"), undefined);
  assert.equal(parseOsc9("   "), undefined);

  const osc99 = createOsc99Parser();
  assert.equal(osc99("i=1:d=0;Codex done"), undefined);
  assert.deepEqual(osc99("i=1:p=body;Build passed"), { title: "Codex done", body: "Build passed" });
  assert.deepEqual(
    osc99("i=2:p=body:e=1;" + Buffer.from("Notification body", "utf8").toString("base64")),
    { title: "Lightty", body: "Notification body" },
  );
});

test("full Kitty Keyboard Protocol avoids Esc delay and dropped chords while keeping zoom and Mosh fallback", () => {
  const k = (ev) => ({ ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, isComposing: false, ...ev });

  // Kitty flags=1 (disambiguate)
  assert.equal(encodeTerminalKey(k({ key: "Escape" }), 1, 0), "\x1b[27u");
  assert.equal(encodeTerminalKey(k({ key: "Tab", ctrlKey: true }), 1, 0), "\x1b[9;5u");
  assert.equal(encodeTerminalKey(k({ key: "Tab", ctrlKey: true, shiftKey: true }), 1, 0), "\x1b[9;6u");
  assert.equal(encodeTerminalKey(k({ key: "Tab", shiftKey: true }), 1, 0), undefined);
  assert.equal(encodeTerminalKey(k({ key: "Backspace", ctrlKey: true }), 1, 0), "\x1b[127;5u");
  assert.equal(encodeTerminalKey(k({ key: " ", shiftKey: true }), 1, 0), "\x1b[32;2u");
  assert.equal(encodeTerminalKey(k({ key: "H", code: "KeyH", ctrlKey: true, shiftKey: true }), 1, 0), "\x1b[104;6u");
  assert.equal(encodeTerminalKey(k({ key: "1", code: "Digit1", ctrlKey: true }), 1, 0), "\x1b[49;5u");
  assert.equal(encodeTerminalKey(k({ key: "?", code: "Slash", ctrlKey: true, shiftKey: true }), 1, 0), "\x1b[47;6u");
  // Kitty flags=5 (disambiguate + alternate keys)
  assert.equal(encodeTerminalKey(k({ key: "H", code: "KeyH", ctrlKey: true, shiftKey: true }), 5, 0), "\x1b[104:72;6u");
  // Do not hijack AltGr character input
  assert.equal(
    encodeTerminalKey(k({ key: "@", code: "KeyQ", ctrlKey: true, altKey: true, getModifierState: (m) => m === "AltGraph" }), 1, 0),
    undefined,
  );
  // Plain mode (e.g. Mosh stripping Kitty negotiation): keep modifiedEnter without polluting plain bash
  assert.equal(encodeTerminalKey(k({ key: "Enter", shiftKey: true }), 0, 0), "\x1b[13;2u");
  assert.equal(encodeTerminalKey(k({ key: "Enter", shiftKey: true }), 0, 2), "\x1b[27;2;13~");
  assert.equal(encodeTerminalKey(k({ key: "Escape" }), 0, 0), undefined);
  assert.equal(encodeTerminalKey(k({ key: "H", code: "KeyH", ctrlKey: true, shiftKey: true }), 0, 0), undefined);
  // modifyOtherKeys=2 encodes extended chords
  assert.equal(encodeTerminalKey(k({ key: "Tab", ctrlKey: true }), 0, 2), "\x1b[27;5;9~");

  // Terminal font zoom shortcuts remain isolated from Ctrl+_ (undo)
  assert.equal(shortcut(k({ key: "=", code: "Equal", ctrlKey: true }), true), "zoom-in");
  assert.equal(shortcut(k({ key: "+", code: "Equal", ctrlKey: true, shiftKey: true }), true), "zoom-in");
  assert.equal(shortcut(k({ key: "+", code: "NumpadAdd", ctrlKey: true }), false), "zoom-in");
  assert.equal(shortcut(k({ key: "-", code: "Minus", ctrlKey: true }), true), "zoom-out");
  assert.equal(shortcut(k({ key: "_", code: "Minus", ctrlKey: true, shiftKey: true }), true), undefined);
  assert.equal(shortcut(k({ key: "0", code: "Digit0", ctrlKey: true }), true), "zoom-reset");
  assert.equal(shortcut(k({ key: "0", code: "Numpad0", ctrlKey: true }), false), "zoom-reset");
});

test("terminal font zoom clamps within bounds and persists to localStorage", () => {
  const saved = new Map();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key) => saved.get(key) ?? null,
      setItem: (key, val) => saved.set(key, String(val)),
    },
  });
  const s = new WorkspaceStore();
  assert.equal(s.terminalFontSize, 13);
  s.zoomTerminal(2);
  assert.equal(s.terminalFontSize, 15);
  assert.equal(saved.get("terminalFontSize"), "15");
  s.zoomTerminal(100);
  assert.equal(s.terminalFontSize, 28);
  s.zoomTerminal(-100);
  assert.equal(s.terminalFontSize, 9);
  s.resetTerminalZoom();
  assert.equal(s.terminalFontSize, 13);
  assert.equal(saved.get("terminalFontSize"), "13");
});

test("local service preview allows only loopback hosts, supports port shorthand, reuses tabs, and never pollutes watches", async () => {
  assert.equal(normalizeLocalServiceUrl("5173"), "http://127.0.0.1:5173/");
  assert.equal(normalizeLocalServiceUrl(":3000/docs?a=1"), "http://127.0.0.1:3000/docs?a=1");
  assert.equal(normalizeLocalServiceUrl("localhost:8080"), "http://localhost:8080/");
  assert.equal(normalizeLocalServiceUrl("https://localhost:8443/app"), "https://localhost:8443/app");
  assert.equal(normalizeLocalServiceUrl("[::1]:8000"), "http://[::1]:8000/");
  assert.equal(isLocalServiceUrl("http://localhost:5173/"), true);
  assert.equal(isLocalServiceUrl("http://127.0.0.1:3000/api"), true);
  assert.equal(isLocalServiceUrl("https://example.com/"), false);
  assert.equal(servicePreviewLabel("http://localhost:5173/docs"), "localhost:5173/docs");
  assert.equal(servicePreviewLabel(""), "Service Preview");
  for (const bad of ["", "0", "70000", "https://example.com", "javascript:alert(1)", "http://u:p@localhost:3000"]) {
    assert.throws(() => normalizeLocalServiceUrl(bad));
  }

  const f = spacesFixture();
  const s = await f.connect();
  const blank = s.openServicePreview();
  assert.equal(blank.service.url, "");
  assert.equal(s.active, blank);
  // Passing a local URL reuses the blank tab and records it in recent visits
  const loaded = s.openServicePreview("5173");
  assert.equal(loaded, blank);
  assert.equal(loaded.service.url, "http://127.0.0.1:5173/");
  assert.deepEqual(s.recentServiceUrls, ["http://127.0.0.1:5173/"]);
  const beforeNonce = loaded.service.nonce;
  // Reopening the same URL reuses and refreshes the tab
  assert.equal(s.openServicePreview("http://127.0.0.1:5173/"), loaded);
  assert.equal(loaded.service.nonce, beforeNonce + 1);
  // Opening a different port creates a separate tab
  const second = s.openServicePreview("localhost:3000");
  assert.notEqual(second, loaded);
  assert.equal(s.space.tabs.length, 2);
  // Refresh and verify neither service:// nor http:// paths enter sync_watches
  await s.refresh();
  const watchCalls = f.calls.filter((r) => r?.op === "sync_watches");
  assert.equal(watchCalls.length > 0, true);
  for (const call of watchCalls) {
    for (const dir of call.dirs) {
      assert.equal(dir.startsWith("/"), true, `unexpected watched dir: ${dir}`);
    }
  }
});

test("project infinite canvas follows herdr focus switches, watches .lightty changes, and locates files in hidden folders", async () => {
  const f = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const orig = ipc.invoke;
  const hiddenEntries = {
    "/workspace": [
      { path: "/workspace/.lightty", name: ".lightty", kind: "directory", size: 0, mtime_ns: "1", readonly: false, is_hidden: true, symlink_target: null },
      { path: "/workspace/x", name: "x", kind: "file", size: 2, mtime_ns: "1", readonly: false, is_hidden: false, symlink_target: null },
    ],
    "/workspace/.lightty": [
      { path: "/workspace/.lightty/assets", name: "assets", kind: "directory", size: 0, mtime_ns: "1", readonly: false, is_hidden: false, symlink_target: null },
      { path: "/workspace/.lightty/canvas.json", name: "canvas.json", kind: "file", size: 20, mtime_ns: "1", readonly: false, is_hidden: false, symlink_target: null },
    ],
    "/workspace/.lightty/assets": [
      { path: "/workspace/.lightty/assets/shot1.png", name: "shot1.png", kind: "file", size: 128, mtime_ns: "1", readonly: false, is_hidden: false, symlink_target: null },
    ],
    "/workspace/other": [],
  };
  ipc.invoke = async (cmd, args) => {
    if (cmd === "helper_request" && args.request?.op === "list_dir" && hiddenEntries[args.request.path]) {
      return { result: "dir_list", entries: hiddenEntries[args.request.path] };
    }
    if (cmd === "helper_request" && args.request?.op === "stat_path") {
      const p = args.request.path;
      for (const list of Object.values(hiddenEntries)) {
        const hit = list.find((e) => e.path === p);
        if (hit) return { result: "stat", entry: hit };
      }
      if (p === "/workspace/other") {
        return {
          result: "stat",
          entry: { path: p, name: "other", kind: "directory", size: 0, mtime_ns: "1", readonly: false, is_hidden: false, symlink_target: null },
        };
      }
    }
    return orig(cmd, args);
  };

  const s = await f.connect();
  const tab = s.openCanvas();
  assert.equal(s.active, tab);
  assert.equal(tab.canvas?.canvasPath, "/workspace/.lightty/canvas.json");
  assert.equal(s.openCanvas(), tab);
  await settle();

  // sync_watches should automatically watch the .lightty directory
  const lastWatch = f.calls.filter((r) => r?.op === "sync_watches").at(-1);
  assert.equal(lastWatch?.dirs.includes("/workspace/.lightty"), true);

  // When external MCP creates .lightty and triggers project-root FsChanged, force resyncing watches
  const watchCountBefore = f.calls.filter((r) => r?.op === "sync_watches").length;
  s.onFsChanged({
    distro: "Ubuntu2",
    event: "fs_changed",
    dirs: ["/workspace"],
    paths: ["/workspace/.lightty"],
  });
  await settle();
  const watchCountAfter = f.calls.filter((r) => r?.op === "sync_watches").length;
  assert.equal(watchCountAfter > watchCountBefore, true);

  // External MCP writing canvas.json increments nonce on FsChanged
  const beforeNonce = tab.canvas.nonce;
  s.onFsChanged({
    distro: "Ubuntu2",
    event: "fs_changed",
    dirs: ["/workspace/.lightty"],
    paths: ["/workspace/.lightty/canvas.json"],
  });
  assert.equal(tab.canvas.nonce, beforeNonce + 1);

  // Clicking an image in canvas locates it inside hidden .lightty/assets/shot1.png
  s.space.sidebarCollapsed = true;
  s.space.showHidden = false;
  await s.locateFileInTree("/workspace/.lightty/assets/shot1.png");
  assert.equal(s.space.sidebarCollapsed, false);
  assert.equal(s.space.sidebarView, "files");
  assert.equal(s.space.showHidden, true);
  assert.equal(s.space.expandedDirs.has("/workspace/.lightty"), true);
  assert.equal(s.space.expandedDirs.has("/workspace/.lightty/assets"), true);
  assert.equal(s.space.selected?.path, "/workspace/.lightty/assets/shot1.png");
  assert.equal(s.space.scrollTargetPath, "/workspace/.lightty/assets/shot1.png");
  assert.equal((s.space.scrollTargetSeq ?? 0) > 0, true);

  // Locating an out-of-project file (e.g. /tmp/ext.png) navigates the tree without rebinding the active canvas
  hiddenEntries["/tmp"] = [
    { path: "/tmp/ext.png", name: "ext.png", kind: "file", size: 64, mtime_ns: "1", readonly: false, is_hidden: false, symlink_target: null },
  ];
  await s.locateFileInTree("/tmp/ext.png");
  assert.equal(s.space.selected?.path, "/tmp/ext.png");
  assert.equal(tab.canvas.canvasPath, "/workspace/.lightty/canvas.json");

  // Switching herdr focus switches the project canvas to the new project automatically
  s.onHerdrFocus({
    distro: "Ubuntu2",
    event: "herdr_focus_changed",
    cwd: "/workspace/other",
    workspace_label: "other",
  });
  await settle();
  assert.equal(tab.canvas.canvasPath, "/workspace/other/.lightty/canvas.json");
});

test("canvas project root normalizes to Git repo root: cd into subdir keeps canvas and never crosses $HOME dotfiles repo", async () => {
  const f = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const orig = ipc.invoke;
  const repos = new Set(["/workspace/repo/.git", "/home/dev/.git"]);
  ipc.invoke = async (cmd, args) => {
    const r = args?.request;
    if (cmd === "helper_request" && r?.op === "stat_path" && r.path.endsWith("/.git")) {
      f.calls.push(r);
      return repos.has(r.path) ? { entry: { path: r.path, kind: "directory" } } : { entry: null };
    }
    return orig(cmd, args);
  };
  const s = await f.connect();
  const tab = s.openCanvas();
  await settle();
  const focus = async (cwd) => {
    s.onHerdrFocus({ distro: "Ubuntu2", event: "herdr_focus_changed", cwd, workspace_label: "x" });
    for (let i = 0; i < 20; i++) await settle();
  };

  await focus("/workspace/repo/src/deep");
  assert.equal(tab.canvas.canvasPath, "/workspace/repo/.lightty/canvas.json");
  const nonce = tab.canvas.nonce;
  await focus("/workspace/repo/src");
  assert.equal(tab.canvas.canvasPath, "/workspace/repo/.lightty/canvas.json");
  assert.equal(tab.canvas.nonce, nonce, "switching subdirectories within the same repo must not reload canvas");

  await focus("/home/dev/notes");
  assert.equal(tab.canvas.canvasPath, "/home/dev/notes/.lightty/canvas.json");
});

test("canvas 3-way merge preserves MCP additions and local drag coordinates; writeCanvasFile uses CAS", async () => {
  const { mergeCanvasDocuments } = await import("../canvas/types.ts");
  const base = {
    version: 1,
    revision: 33,
    updated_at: "2026-12-24T14:10:00Z",
    viewport: { x: 0, y: 0, zoom: 1 },
    ui: { selected_node_ids: [] },
    nodes: [
      { id: "prompt-cat", type: "prompt", title: "Prompt", position: { x: 147.9, y: 287.2 }, data: { text: "Draw a small kitten" }, status: "idle", error: null },
      { id: "gen-cat", type: "generator", title: "Generator", position: { x: 520.5, y: 133.1 }, data: { provider: "mcp:demo-image" }, status: "done", error: null },
      { id: "img-cat", type: "image", title: "cat.png", position: { x: 900, y: 133.1 }, data: { path: "/proj/.lightty/assets/cat.png" }, status: "done", error: null },
    ],
    edges: [
      { id: "e-cat-1", source: "prompt-cat", source_handle: "text", target: "gen-cat", target_handle: "prompt" },
      { id: "e-cat-2", source: "gen-cat", source_handle: "output", target: "img-cat", target_handle: "media" },
    ],
  };

  // External MCP (pi) adds 3 dog nodes on top of base and generates up to revision 36
  const remote = {
    ...base,
    revision: 36,
    nodes: [
      ...base.nodes,
      { id: "prompt-2b978ec2", type: "prompt", title: "Puppy Prompt", position: { x: 80, y: 500 }, data: { text: "Draw a puppy" }, status: "idle", error: null },
      { id: "generator-2f6cc6a0", type: "generator", title: "Generator", position: { x: 460, y: 500 }, data: { provider: "mcp:demo-image", model: "gpt-image-2" }, status: "done", error: null, output_paths: ["/proj/.lightty/assets/dog.png"] },
      { id: "image-adff75fc", type: "image", title: "dog.png", position: { x: 840, y: 500 }, data: { path: "/proj/.lightty/assets/dog.png" }, status: "done", error: null },
    ],
    edges: [
      ...base.edges,
      { id: "e-dog-1", source: "prompt-2b978ec2", source_handle: "text", target: "generator-2f6cc6a0", target_handle: "prompt" },
      { id: "e-dog-2", source: "generator-2f6cc6a0", source_handle: "output", target: "image-adff75fc", target_handle: "media" },
    ],
  };

  // Frontend on stale snapshot only dragged the cat generator position, bumping revision to 34
  const local = {
    ...base,
    revision: 34,
    nodes: base.nodes.map((n) => (n.id === "gen-cat" ? { ...n, position: { x: 479.1, y: -191.1 } } : n)),
  };

  const merged = mergeCanvasDocuments(base, local, remote);
  assert.equal(merged.revision, 37);
  assert.equal(merged.nodes.length, 6);
  assert.equal(merged.edges.length, 4);
  const movedCat = merged.nodes.find((n) => n.id === "gen-cat");
  assert.deepEqual(movedCat?.position, { x: 479.1, y: -191.1 });
  assert.ok(merged.nodes.find((n) => n.id === "prompt-2b978ec2"));
  assert.ok(merged.nodes.find((n) => n.id === "generator-2f6cc6a0"));
  assert.ok(merged.nodes.find((n) => n.id === "image-adff75fc"));

  // Verify writeCanvasFile uses force_overwrite: false and returns conflict: true on disk mismatch
  const f = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const orig = ipc.invoke;
  let sawForceFalse = false;
  ipc.invoke = async (cmd, args) => {
    if (cmd === "helper_request" && args.request?.op === "stat_path" && args.request.path === "/workspace/.lightty") {
      return {
        result: "stat",
        entry: { path: "/workspace/.lightty", name: ".lightty", kind: "directory", size: 0, mtime_ns: "1", readonly: false, is_hidden: true, symlink_target: null },
      };
    }
    if (cmd === "helper_request" && args.request?.op === "write_text_file" && args.request.path === "/workspace/.lightty/canvas.json") {
      sawForceFalse = args.request.force_overwrite === false && args.request.expected_mtime_ns === "100";
      return { result: "error", kind: "write_conflict", current_size: 999, current_mtime_ns: "200" };
    }
    return orig(cmd, args);
  };
  const s = await f.connect();
  const res = await s.writeCanvasFile("/workspace/.lightty/canvas.json", "{}", { size: 10, mtime_ns: "100" });
  assert.equal(sawForceFalse, true);
  assert.deepEqual(res, { ok: false, conflict: true });

  // Concurrent canvas_run_node saving done+image while UI adds a video node must retain both additions and done status
  const runBase = {
    ...base,
    revision: 47,
    nodes: [
      ...base.nodes,
      { id: "generator-da6ae65c", type: "generator", title: "Puppy Gen", position: { x: 460, y: 500 }, data: { provider: "mcp:demo-image" }, status: "running", error: null },
    ],
  };
  const uiAddedVideo = {
    ...runBase,
    revision: 48,
    nodes: [
      ...runBase.nodes,
      { id: "video-5bed2b16", type: "video", title: "Video", position: { x: 100, y: 700 }, data: { path: "" }, status: "idle", error: null },
    ],
  };
  const mcpFinishedRun = {
    ...runBase,
    revision: 48,
    nodes: [
      ...base.nodes,
      { id: "generator-da6ae65c", type: "generator", title: "Puppy Gen", position: { x: 460, y: 500 }, data: { provider: "mcp:demo-image" }, status: "done", error: null, output_paths: ["/proj/.lightty/assets/dog2.png"] },
      { id: "image-9c0868d6", type: "image", title: "dog2.png", position: { x: 840, y: 500 }, data: { path: "/proj/.lightty/assets/dog2.png" }, status: "done", error: null },
    ],
    edges: [
      ...runBase.edges,
      { id: "e-generator-da6ae65c-image-9c0868d6", source: "generator-da6ae65c", source_handle: "output", target: "image-9c0868d6", target_handle: "media" },
    ],
  };
  const mergedRun = mergeCanvasDocuments(runBase, uiAddedVideo, mcpFinishedRun);
  assert.equal(mergedRun.revision, 49);
  assert.equal(mergedRun.nodes.find((n) => n.id === "generator-da6ae65c")?.status, "done");
  assert.ok(mergedRun.nodes.find((n) => n.id === "video-5bed2b16"));
  assert.ok(mergedRun.nodes.find((n) => n.id === "image-9c0868d6"));
  assert.ok(mergedRun.edges.find((e) => e.id === "e-generator-da6ae65c-image-9c0868d6"));
});

test("Zh/En language toggle persists, re-projects tree labels, localizes prompts, and syncs usage URL", async () => {
  const f = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const orig = ipc.invoke;
  ipc.invoke = async (cmd, args) => {
    if (cmd === "create_usage_session") {
      return { token: "tok123", url: "http://127.0.0.1:43210/usage/tok123/inspector.html" };
    }
    if (cmd === "revoke_usage_session") return null;
    return orig(cmd, args);
  };

  const s = await f.connect();
  assert.equal(s.lang, "en");
  assert.equal(servicePreviewLabel("", s.lang), "Service Preview");

  // Empty directory row starts in English
  s.space.cache.set("/workspace", { status: "loaded", entries: [] });
  s.space.rows = projectTree("/workspace", s.space.cache, s.space.expandedDirs, s.lang);
  assert.equal(s.space.rows[0].message, "Empty folder");

  // Switch to Chinese: persists, updates tree rows, validation messages, dialogs, and usage URL
  s.toggleLang();
  assert.equal(s.lang, "zh");
  assert.equal(localStorage.getItem("lang"), "zh");
  assert.equal(s.space.rows[0].message, "空目录");
  assert.equal(servicePreviewLabel("", s.lang), "服务预览");
  assert.throws(() => s.createRemote("-bad", "ssh"), /SSH/);
  assert.throws(() => normalizeLocalServiceUrl("", "zh"), /5173/);

  await s.openUsageDashboard();
  assert.equal(
    s.usageSession?.url,
    "http://127.0.0.1:43210/usage/tok123/inspector.html?tz=local&altTz=UTC&lang=zh",
  );

  // Switch back to English and verify restoration
  s.toggleLang();
  assert.equal(s.lang, "en");
  assert.equal(localStorage.getItem("lang"), "en");
  assert.equal(s.space.rows[0].message, "Empty folder");
  assert.equal(servicePreviewLabel("", s.lang), "Service Preview");

  // Fresh store reads persisted preference from localStorage
  localStorage.setItem("lang", "zh");
  const s2 = new WorkspaceStore();
  assert.equal(s2.lang, "zh");
  s2.setLang("en");
  assert.equal(s2.lang, "en");
});

test("RootTokenView cooldown matrix excludes unattributed unknown bucket while preserving hero token totals", async () => {
  const els = new Map();
  const makeStub = (id) => ({
    id,
    hidden: false,
    textContent: "",
    innerHTML: "",
    value: "",
    style: {},
    dataset: {},
    className: "",
    classList: {
      add() {},
      remove() {},
      toggle() {},
      contains() { return false; },
    },
    setAttribute() {},
    getAttribute() { return null; },
    addEventListener() {},
    querySelector() { return null; },
    querySelectorAll() { return []; },
    getBoundingClientRect() { return { left: 0, top: 0, width: 620, height: 240 }; },
    closest() { return null; },
  });
  const prevDoc = globalThis.document;
  const prevRaf = globalThis.requestAnimationFrame;
  const prevWinAdd = globalThis.window?.addEventListener;
  if (globalThis.window && !globalThis.window.addEventListener) {
    globalThis.window.addEventListener = () => {};
  }
  globalThis.requestAnimationFrame = (fn) => { fn(0); return 1; };
  globalThis.document = {
    documentElement: { lang: "en", dataset: {} },
    title: "",
    getElementById(id) {
      if (!els.has(id)) els.set(id, makeStub(id));
      return els.get(id);
    },
    querySelectorAll() { return []; },
    addEventListener() {},
  };
  try {
    const { RootTokenView } = await import("../../src-tauri/usage-web/root-tokens.js");
    const nowSec = Math.floor(Date.now() / 1000);
    const hourTs = nowSec - (nowSec % 3600);

    RootTokenView.accept({
      generatedAtUnix: nowSec,
      scanDurationMs: 5,
      agents: [
        { agent: "codex", sessions: 1, files: 1 },
        { agent: "agy", sessions: 1, files: 1 },
      ],
      timeline: [
        {
          ts: hourTs,
          agent: "codex",
          model: "gpt-5.4",
          calls: 2,
          usage: { inputTokens: 10000, cacheReadTokens: 8000, cacheWriteTokens: 0, outputTokens: 2000, thinkingTokens: 0, totalTokens: 12000 },
        },
        {
          ts: hourTs,
          agent: "agy",
          model: "unknown",
          calls: 1,
          usage: { inputTokens: 2500, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 500, thinkingTokens: 0, totalTokens: 3000 },
        },
      ],
      survival: [
        { ts: hourTs, agent: "codex", model: "gpt-5.4", hits: [1, 0, 0, 0, 0, 0, 0], misses: [0, 0, 0, 0, 0, 0, 0] },
        { ts: hourTs, agent: "agy", model: "unknown", hits: [0, 0, 0, 0, 0, 0, 0], misses: [1, 0, 0, 0, 0, 0, 0] },
      ],
    });

    assert.equal(els.get("rtHeroVal").textContent, "15.0K");
    const matrixHTML = els.get("rtCacheBody").innerHTML;
    assert.match(matrixHTML, /codex::gpt-5\.4/);
    assert.doesNotMatch(matrixHTML, /agy::unknown/);

    // Boundary case: when a period has only unattributed legacy calls, show empty cooldown state instead of a fake "unknown" row
    RootTokenView.accept({
      generatedAtUnix: nowSec,
      scanDurationMs: 3,
      agents: [{ agent: "agy", sessions: 1, files: 1 }],
      timeline: [
        {
          ts: hourTs,
          agent: "agy",
          model: "unknown",
          calls: 1,
          usage: { inputTokens: 2500, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 500, thinkingTokens: 0, totalTokens: 3000 },
        },
      ],
      survival: [],
    });
    assert.equal(els.get("rtHeroVal").textContent, "3.0K");
    assert.match(els.get("rtCacheBody").innerHTML, /rt-cache-empty/);
    assert.doesNotMatch(els.get("rtCacheBody").innerHTML, /agy::unknown/);
  } finally {
    if (globalThis.window && prevWinAdd === undefined) delete globalThis.window.addEventListener;
    globalThis.document = prevDoc;
    globalThis.requestAnimationFrame = prevRaf;
  }
});

test("AuditInspectorView renders ~/.claude audit with sing-box contact gate when disabled and full live egress when enabled", async () => {
  const els = new Map();
  const makeStub = (id) => {
    const classes = new Set();
    return {
      id,
      hidden: false,
      textContent: "",
      innerHTML: "",
      title: "",
      value: "",
      offsetWidth: 160,
      scrollTop: 0,
      clientHeight: 400,
      style: {},
      dataset: {},
      className: "",
      classList: {
        add(...xs) { xs.forEach((x) => classes.add(x)); },
        remove(...xs) { xs.forEach((x) => classes.delete(x)); },
        toggle(x, force) {
          if (force === undefined) classes.has(x) ? classes.delete(x) : classes.add(x);
          else if (force) classes.add(x);
          else classes.delete(x);
        },
        replace(a, b) { classes.delete(a); classes.add(b); },
        contains(x) { return classes.has(x); },
      },
      setAttribute() {},
      getAttribute() { return null; },
      addEventListener() {},
      focus() {},
      querySelector() { return null; },
      querySelectorAll() { return []; },
      getBoundingClientRect() { return { left: 0, top: 0, width: 620, height: 240 }; },
      closest() { return null; },
    };
  };
  const prevDoc = globalThis.document;
  const prevRaf = globalThis.requestAnimationFrame;
  const prevWin = globalThis.window;
  const prevFetch = globalThis.fetch;
  globalThis.requestAnimationFrame = (fn) => { fn(0); return 1; };
  globalThis.window = {
    __LIGHTTY_NO_AUTO_INIT__: true,
    location: { search: "" },
    addEventListener() {},
    matchMedia() { return { matches: false, addEventListener() {} }; },
    parent: null,
  };
  globalThis.fetch = async () => ({ ok: true, json: async () => ({ paramsPretty: "curl https://api.anthropic.com" }) });
  globalThis.document = {
    documentElement: { lang: "en", dataset: {} },
    title: "",
    getElementById(id) {
      if (!els.has(id)) els.set(id, makeStub(id));
      return els.get(id);
    },
    querySelectorAll() { return []; },
    addEventListener() {},
  };

  try {
    const { AuditInspectorView } = await import("../../src-tauri/usage-web/inspector.js");
    const ts = 1796083260;
    const baseTool = {
      id: "t1",
      sessionId: "sess-1",
      project: "~/work",
      model: "claude-opus-4-6",
      ts,
      toolName: "Bash",
      summary: "curl https://api.anthropic.com",
      riskLevel: "low",
      riskTags: ["network_cli"],
      riskReasons: ["Used network CLI curl"],
    };

    // 1. Open-source default (singBoxEnabled: false): ~/.claude audits normally, isolation panel shows contact 1779596108
    AuditInspectorView.setLang("en");
    AuditInspectorView.accept({
      scanDurationMs: 8,
      overview: {
        totalSessions: 1,
        activeSessions: 1,
        subagentSessions: 0,
        totalModelCalls: 3,
        totalToolCalls: 1,
        totalTokens: 12000,
        outputTokens: 2000,
        thinkingPct: 10,
        cacheHitPct: 80,
        totalCostUsd: 42.5,
        paybackRatio: 0,
        paybackMonths: 0,
        highRiskCount: 0,
        mediumRiskCount: 0,
        lowRiskCount: 1,
        browserCallsCount: 0,
        singBoxEnabled: false,
        singBoxTotalConns: 0,
        singBoxNonCompliantCount: 0,
        singBoxAnthropicConns: 0,
        singBoxBrowserConns: 0,
        singBoxLastIface: "",
      },
      models: [{ model: "claude-opus-4-6", displayName: "Opus", totalCalls: 3, mainCalls: 3, subagentCalls: 0, sharePct: 100, outputTokens: 2000, thinkingTokens: 200, cacheReadTokens: 8000, cacheCreateTokens: 0, cacheHitPct: 80 }],
      timeline: [{ ts, m: "claude-opus-4-6", o: 2000, t: 12000 }],
      sessions: [{ id: "sess-1", project: "~/work", modelCalls: 3, toolCalls: 1, outputTokens: 2000, lastTs: ts, highRisks: 0, mediumRisks: 0 }],
      toolCalls: [baseTool],
      singBoxDomains: [],
      singBoxWindows: [],
      singBoxAlerts: [],
    });

    assert.equal(els.get("navToolsCount").textContent, "1");
    assert.equal(els.get("ovTokens").textContent, "12.0K");
    assert.equal(els.get("ovPayback").textContent, "$42.50");
    assert.match(els.get("ovSafetySub").textContent, /1779596108/);
    assert.equal(els.get("sbGate").hidden, false);
    assert.equal(els.get("sbLive").hidden, true);
    assert.match(els.get("sbGate").innerHTML, /sing-box/i);
    assert.match(els.get("sbGate").innerHTML, /1779596108/);

    await AuditInspectorView.selectTool(baseTool);
    assert.match(els.get("dSingBoxList").innerHTML, /1779596108/);

    // Switch to Chinese: contact notice and gate copy localize cleanly
    AuditInspectorView.setLang("zh");
    assert.match(els.get("sbGate").innerHTML, /隔离环境/);
    assert.match(els.get("sbGate").innerHTML, /1779596108/);
    assert.match(els.get("ovSafetySub").textContent, /1779596108/);

    // 2. Configured isolation environment (singBoxEnabled: true): gate hides, live egress & correlation render normally
    AuditInspectorView.setLang("en");
    AuditInspectorView.accept({
      scanDurationMs: 12,
      overview: {
        totalSessions: 1,
        activeSessions: 1,
        subagentSessions: 0,
        totalModelCalls: 3,
        totalToolCalls: 1,
        totalTokens: 12000,
        outputTokens: 2000,
        thinkingPct: 10,
        cacheHitPct: 80,
        totalCostUsd: 42.5,
        paybackRatio: 2.1,
        paybackMonths: 1,
        highRiskCount: 1,
        mediumRiskCount: 0,
        lowRiskCount: 1,
        browserCallsCount: 1,
        singBoxEnabled: true,
        singBoxTotalConns: 2,
        singBoxNonCompliantCount: 1,
        singBoxAnthropicConns: 1,
        singBoxBrowserConns: 0,
        singBoxLastIface: "eth0",
      },
      models: [],
      timeline: [{ ts, m: "claude-opus-4-6", o: 2000, t: 12000 }],
      sessions: [{ id: "sess-1", project: "~/work", modelCalls: 3, toolCalls: 1, outputTokens: 2000, lastTs: ts, highRisks: 0, mediumRisks: 0 }],
      toolCalls: [baseTool],
      singBoxDomains: [
        { host: "api.anthropic.com", outbound: "hysteria2[isolated]", category: "anthropic", count: 1, lastTs: ts + 5, isNonCompliant: false },
        { host: "leak.example.com", outbound: "direct[direct]", category: "other", count: 1, lastTs: ts + 8, isNonCompliant: true },
      ],
      singBoxWindows: [
        { firstTs: ts + 2, lastTs: ts + 6, outbound: "hysteria2[isolated]", host: "api.anthropic.com", category: "anthropic", count: 1, isNonCompliant: false },
      ],
      singBoxAlerts: [
        { ts: ts + 8, level: "CRITICAL", kind: "non_compliant_outbound", message: "Non-compliant outbound -> leak.example.com:443" },
      ],
    });

    assert.equal(els.get("sbGate").hidden, true);
    assert.equal(els.get("sbLive").hidden, false);
    assert.equal(els.get("navSbCount").textContent, "2");
    assert.match(els.get("sbDomainTbody").innerHTML, /api\.anthropic\.com/);
    assert.match(els.get("sbDomainTbody").innerHTML, /leak\.example\.com/);
    assert.match(els.get("sbAlertsList").innerHTML, /non_compliant_outbound/);
    assert.equal(els.get("ovPayback").textContent, "2.1x");

    await AuditInspectorView.selectTool(baseTool);
    assert.match(els.get("dSingBoxList").innerHTML, /api\.anthropic\.com/);
    assert.doesNotMatch(els.get("dSingBoxList").innerHTML, /1779596108/);
  } finally {
    globalThis.document = prevDoc;
    globalThis.requestAnimationFrame = prevRaf;
    globalThis.window = prevWin;
    globalThis.fetch = prevFetch;
  }
});

test("WorkspaceStore queries and installs herdr-rail through active target helper without echoing secrets", async () => {
  const f = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const seen = [];
  const orig = ipc.invoke;
  ipc.invoke = async (cmd, args) => {
    if (cmd === "helper_request" && (args?.request?.op === "get_herdr_rail_status" || args?.request?.op === "install_herdr_rail")) {
      seen.push(args);
      const status = {
        missing_deps: [],
        herdr_installed: true,
        herdr_bin: "/home/dev/.local/bin/herdr",
        herdr_version: "herdr 0.9.5",
        plugin_installed: args.request.op === "install_herdr_rail",
        plugin_source: args.request.op === "install_herdr_rail" ? "local:/home/dev/.local/share/herdr-rail" : null,
        keybindings_configured: args.request.op === "install_herdr_rail",
        config_path: "/home/dev/.config/herdr/config.toml",
        install_dir: "/home/dev/.local/share/herdr-rail",
        env_path: "/home/dev/.config/polyglot-llm/.env",
        env_configured: args.request.op === "install_herdr_rail",
        base_url: args.request.base_url ?? "",
        model: args.request.model ?? "",
        fallbacks: args.request.fallbacks ?? "",
        has_api_key: args.request.op === "install_herdr_rail",
      };
      return args.request.op === "get_herdr_rail_status"
        ? { result: "herdr_rail_status", ...status }
        : {
            result: "herdr_rail_installed",
            status,
            installed_herdr: false,
            installed_plugin: true,
            updated_keybindings: true,
            updated_env: true,
            reloaded_herdr: true,
          };
    }
    return orig(cmd, args);
  };

  const s = await f.connect();
  const before = await s.getHerdrRailStatus();
  assert.equal(before.herdr_installed, true);
  assert.equal(before.plugin_installed, false);

  const after = await s.installHerdrRail({
    installHerdr: true,
    configureKeybindings: true,
    baseUrl: "  https://api.example.com/v1  ",
    apiKey: "   ",
    model: "  deepseek-chat ",
    fallbacks: " fb-1 ",
  });
  assert.equal(after.installed_plugin, true);
  assert.equal(after.status.plugin_installed, true);
  assert.equal(seen.length, 2);
  assert.equal(seen[1].distro, "Ubuntu2");
  assert.deepEqual(seen[1].request, {
    op: "install_herdr_rail",
    install_herdr: true,
    configure_keybindings: true,
    base_url: "https://api.example.com/v1",
    model: "deepseek-chat",
    fallbacks: "fb-1",
  });
  assert.equal("api_key" in seen[1].request, false, "blank apiKey must be omitted so existing secret stays untouched");
});

test("modelCapabilities resolves Seedance/image specs and rejects incompatible image/video edge connections", async () => {
  const capsMod = await import("../canvas/modelCapabilities.ts");

  const mini = capsMod.getModelCapabilities("video", "doubao-seedance-2-0-mini-260615");
  assert.deepEqual(mini.resolutions, ["480p", "720p"]);
  assert.equal(mini.defaultDuration, 4);
  assert.equal(mini.maxRefImages, 2);
  assert.equal(mini.supportsImageInput, true);
  assert.equal(mini.supportsAudio, true);

  const pro26 = capsMod.getModelCapabilities("video", "doubao-seedance-2-6-261215");
  assert.ok(pro26.resolutions.includes("1080p"));
  assert.ok(pro26.durations.includes(15));
  assert.equal(pro26.maxRefImages, 6);
  assert.ok(pro26.modes.includes("multi_ref"));

  const t2vOnly = capsMod.getModelCapabilities("video", "demo-t2v-v1");
  assert.equal(t2vOnly.supportsImageInput, false);
  assert.equal(t2vOnly.maxRefImages, 0);
  assert.deepEqual(t2vOnly.modes, ["t2v"]);

  const imgNode = { id: "i1", type: "image", data: {} };
  const vidNode = { id: "v1", type: "video", data: {} };

  // 不支持图片输入的视频模型：连入图片节点必须被拒并给出明确中文提示
  const rejectT2v = capsMod.validateGeneratorEdge(
    imgNode,
    { id: "g1", type: "generator", data: { media_kind: "video", model: "demo-t2v-v1", mode: "t2v" } },
    0,
    "zh",
  );
  assert.equal(rejectT2v.ok, false);
  assert.match(rejectT2v.reason, /不接受输入图片/);

  // 超出最大参考图数量时拒绝
  const rejectOverLimit = capsMod.validateGeneratorEdge(
    imgNode,
    { id: "g2", type: "generator", data: { media_kind: "video", model: "doubao-seedance-2-0-mini-260615", mode: "first_last" } },
    2,
    "zh",
  );
  assert.equal(rejectOverLimit.ok, false);
  assert.match(rejectOverLimit.reason, /最多支持 2 张/);

  // 生图模型不接受视频节点输入
  const rejectVideoToImg = capsMod.validateGeneratorEdge(
    vidNode,
    { id: "g3", type: "generator", data: { media_kind: "image", model: "gpt-image-2" } },
    0,
    "zh",
  );
  assert.equal(rejectVideoToImg.ok, false);
  assert.match(rejectVideoToImg.reason, /不接受输入视频/);

  // 支持图生视频的模型在 t2v 模式下连入图片，自动切到 i2v
  const okI2v = capsMod.validateGeneratorEdge(
    imgNode,
    { id: "g4", type: "generator", data: { media_kind: "video", model: "doubao-seedance-2-5-260628", mode: "t2v" } },
    0,
    "zh",
  );
  assert.equal(okI2v.ok, true);
  assert.equal(okI2v.nextMode, "i2v");

  // 已有图片连线后再切到不支持图片的模型，运行前校验必须报错
  const runErr = capsMod.validateGeneratorState(
    { id: "g5", type: "generator", data: { media_kind: "video", model: "demo-t2v-v1" } },
    1,
    0,
    "zh",
  );
  assert.match(runErr, /不接受输入图片/);

  // 英文提示及多图模式自动升级（1->2 首尾帧，2->3 多图参考）
  const rejectT2vEn = capsMod.validateGeneratorEdge(
    imgNode,
    { id: "g1", type: "generator", data: { media_kind: "video", model: "demo-t2v-v1", mode: "t2v" } },
    0,
    "en",
  );
  assert.equal(rejectT2vEn.ok, false);
  assert.match(rejectT2vEn.reason, /does not accept image inputs/);

  const promoteFirstLast = capsMod.validateGeneratorEdge(
    imgNode,
    { id: "g4", type: "generator", data: { media_kind: "video", model: "doubao-seedance-2-5-260628", mode: "i2v" } },
    1,
    "zh",
  );
  assert.equal(promoteFirstLast.ok, true);
  assert.equal(promoteFirstLast.nextMode, "first_last");

  const promoteMultiRef = capsMod.validateGeneratorEdge(
    imgNode,
    { id: "g4", type: "generator", data: { media_kind: "video", model: "doubao-seedance-2-5-260628", mode: "first_last" } },
    2,
    "zh",
  );
  assert.equal(promoteMultiRef.ok, true);
  assert.equal(promoteMultiRef.nextMode, "multi_ref");

  // 切换模型时把高配模型独有参数收敛到目标模型合法范围
  const clamped = capsMod.normalizeGeneratorDataForModel(
    "video",
    "doubao-seedance-2-0-mini-260615",
    { media_kind: "video", model: "doubao-seedance-2-6-261215", mode: "multi_ref", duration: 15, resolution: "1080p", ratio: "9:16" },
  );
  assert.equal(clamped.mode, "t2v");
  assert.equal(clamped.duration, 4);
  assert.equal(clamped.resolution, "480p");
  assert.equal(clamped.ratio, "9:16");
});

test("WorkspaceStore reads and saves unified Lightty settings while omitting blank API keys", async () => {
  const f = spacesFixture();
  const ipc = window.__TAURI_INTERNALS__;
  const seen = [];
  const orig = ipc.invoke;
  ipc.invoke = async (cmd, args) => {
    if (cmd === "helper_request" && (args?.request?.op === "get_lightty_settings" || args?.request?.op === "save_lightty_settings")) {
      seen.push(args);
      return {
        result: "lightty_settings",
        canvas_providers_path: "/home/dev/.config/lightty/canvas-providers.json",
        config_path: "/home/dev/.config/lightty/config.json",
        image_base_url: "https://api.finecat.life",
        image_model: "gpt-image-2",
        has_image_api_key: args.request.op === "save_lightty_settings",
        video_base_url: "https://api.finecat.life",
        video_model: "doubao-seedance-2-5-260628",
        has_video_api_key: args.request.op === "save_lightty_settings",
        default_image_provider: "api:finecat-image",
        default_video_provider: "api:finecat-video",
        canvas_mcp_bin: "/home/dev/.local/bin/lightty-canvas-mcp",
        canvas_mcp_agents: [
          { id: "claude", name: "Claude Code", config_path: "/home/dev/.claude.json", detected: true, enabled: false },
          { id: "codex", name: "Codex", config_path: "/home/dev/.codex/config.toml", detected: true, enabled: true },
        ],
        default_root: "",
        claude_dir: "",
        singbox_log: "",
        singbox_expected_tag: "",
        browser_wrapper: "",
        monthly_fixed_cost_usd: "",
      };
    }
    return orig(cmd, args);
  };

  const s = await f.connect();
  const initial = await s.getLighttySettings();
  assert.equal(initial.image_base_url, "https://api.finecat.life");
  assert.equal(initial.canvas_mcp_agents.length, 2);

  const saved = await s.saveLighttySettings({
    imageBaseUrl: " https://api.finecat.life ",
    imageApiKey: "   ",
    imageModel: " gpt-image-2 ",
    videoBaseUrl: " https://api.finecat.life ",
    videoApiKey: " sk-vid-test ",
    videoModel: " doubao-seedance-2-5-260628 ",
    canvasMcpAgents: ["claude", "codex"],
  });
  assert.equal(saved.has_video_api_key, true);
  assert.equal("image_api_key" in seen[1].request, false, "blank imageApiKey must be omitted");
  assert.equal(seen[1].request.video_api_key, "sk-vid-test");
  assert.deepEqual(seen[1].request.canvas_mcp_agents, ["claude", "codex"]);

  // 保存工作台字段时未传 canvasMcpAgents，不应触碰 Agent MCP 配置
  await s.saveLighttySettings({ defaultRoot: "/workpace" });
  assert.equal("canvas_mcp_agents" in seen[2].request, false);
});

test("usage dashboard timezone helpers match Intl across IANA zones and avoid per-point formatter churn", async () => {
  const { computeTimelineStats, formatDayKey, formatDateTime, getHourInTZ } = await import(
    "../../src-tauri/usage-web/shared/tz.js"
  );
  const sampleTs = [1735689600, 1741514400, 1751328000, 1762070400, 1796083260];
  for (const iana of ["UTC", "Asia/Shanghai", "America/Los_Angeles", "Asia/Kathmandu"]) {
    const dayFmt = new Intl.DateTimeFormat("en-CA", {
      timeZone: iana,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
    });
    const hrFmt = new Intl.DateTimeFormat("en-CA", {
      timeZone: iana,
      hour: "2-digit",
      hourCycle: "h23",
    });
    for (const ts of sampleTs) {
      assert.equal(formatDayKey(ts, iana), dayFmt.format(new Date(ts * 1000)), `${iana} day @ ${ts}`);
      assert.equal(getHourInTZ(ts, iana), Number(hrFmt.format(new Date(ts * 1000))) % 24, `${iana} hour @ ${ts}`);
      assert.match(formatDateTime(ts, iana, true), /^\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
      assert.match(formatDateTime(ts, iana, false), /^\d{2}-\d{2} \d{2}:\d{2}$/);
    }
  }

  // 10,000 timeline points must compute well under 150ms (was >5,000ms before caching)
  const now = Math.floor(Date.now() / 1000);
  const timeline = Array.from({ length: 10000 }, (_, i) => ({ ts: now - i * 300, o: 50, t: 250 }));
  const t0 = performance.now();
  const statsLocal = computeTimelineStats(timeline, "local");
  const localMs = performance.now() - t0;
  const t1 = performance.now();
  const statsLa = computeTimelineStats(timeline, "America/Los_Angeles");
  const laMs = performance.now() - t1;
  assert.ok(statsLocal.activeDays > 0 && statsLa.activeDays > 0);
  assert.ok(localMs < 150, `expected computeTimelineStats(local) < 150ms, got ${localMs.toFixed(1)}ms`);
  assert.ok(laMs < 150, `expected computeTimelineStats(LA) < 150ms, got ${laMs.toFixed(1)}ms`);
});

test("RootTokenView.activate avoids redundant re-fetch on repeated tab switches while honoring tz changes", async () => {
  const els = new Map();
  const makeStub = (id) => ({
    id,
    hidden: false,
    textContent: "",
    innerHTML: "",
    value: "",
    style: {},
    dataset: {},
    className: "",
    classList: {
      add() {},
      remove() {},
      toggle() {},
      contains(cls) {
        return id === "view-rootTokens" && cls === "is-active";
      },
    },
    setAttribute() {},
    getAttribute() { return null; },
    addEventListener() {},
    querySelector() { return null; },
    querySelectorAll() { return []; },
    getBoundingClientRect() { return { left: 0, top: 0, width: 620, height: 240 }; },
    closest() { return null; },
  });
  const prevDoc = globalThis.document;
  const prevRaf = globalThis.requestAnimationFrame;
  const prevFetch = globalThis.fetch;
  const prevWin = globalThis.window;
  globalThis.window = {
    ...(prevWin || {}),
    addEventListener: prevWin?.addEventListener || (() => {}),
    matchMedia: prevWin?.matchMedia || (() => ({ matches: false, addEventListener() {} })),
  };
  globalThis.requestAnimationFrame = (fn) => { fn(0); return 1; };
  globalThis.document = {
    documentElement: { lang: "en", dataset: {} },
    title: "",
    getElementById(id) {
      if (!els.has(id)) els.set(id, makeStub(id));
      return els.get(id);
    },
    querySelectorAll() { return []; },
    addEventListener() {},
  };
  let fetchCount = 0;
  const nowSec = Math.floor(Date.now() / 1000);
  const hourTs = nowSec - (nowSec % 3600);
  globalThis.fetch = async () => {
    fetchCount++;
    return {
      ok: true,
      json: async () => ({
        generatedAtUnix: nowSec,
        scanDurationMs: 4,
        agents: [{ agent: "codex", sessions: 1, files: 1 }],
        timeline: [
          {
            ts: hourTs,
            agent: "codex",
            model: "gpt-5.4",
            calls: 1,
            usage: { inputTokens: 1000, cacheReadTokens: 500, cacheWriteTokens: 0, outputTokens: 200, thinkingTokens: 0, totalTokens: 1200 },
          },
        ],
        survival: [],
      }),
    };
  };
  try {
    const { RootTokenView } = await import("../../src-tauri/usage-web/root-tokens.js?perf-test");
    await RootTokenView.activate("local");
    assert.equal(fetchCount, 1);
    // Repeated tab switch back to Root Token within cache window must not trigger another backend fetch
    await RootTokenView.activate("local");
    assert.equal(fetchCount, 1, "repeated tab switch must reuse cached data instead of re-fetching");
    // Explicit refresh still fetches fresh data
    await RootTokenView.refresh();
    assert.equal(fetchCount, 2);

    // Background preload fetches silently while hidden, then activate() renders with zero extra fetch
    let activeTab = false;
    els.get("view-rootTokens").classList.contains = (cls) => activeTab && cls === "is-active";
    const { RootTokenView: FreshRoot } = await import("../../src-tauri/usage-web/root-tokens.js?preload-test");
    const beforePreload = fetchCount;
    await FreshRoot.preload("local");
    assert.equal(fetchCount, beforePreload + 1);
    activeTab = true;
    await FreshRoot.activate("local");
    assert.equal(fetchCount, beforePreload + 1, "activate after preload must render cached data with zero extra fetch");
  } finally {
    globalThis.window = prevWin;
    globalThis.document = prevDoc;
    globalThis.requestAnimationFrame = prevRaf;
    globalThis.fetch = prevFetch;
  }
});

test("canvas IME guard buffers pinyin composition, blocks external clobber, and isolates xyflow key events", async () => {
  const { imeTransition, shouldIsolateCanvasKeyEvent } = await import("../canvas/imeGuard.ts");

  let st = { draft: "初始", composing: false };
  // 1. 开始拼音输入，不提交中间态
  let res = imeTransition(st, { type: "compositionStart" });
  st = res.state;
  assert.equal(st.composing, true);
  assert.equal(res.commit, undefined);

  res = imeTransition(st, { type: "change", value: "初始ni'hao", isComposing: true });
  st = res.state;
  assert.equal(st.draft, "初始ni'hao");
  assert.equal(res.commit, undefined, "mid-composition pinyin must not trigger setNodes/save");

  // 2. 组合期间磁盘/外部同步不得覆盖草稿打断输入法
  res = imeTransition(st, { type: "externalSync", value: "初始" });
  st = res.state;
  assert.equal(st.draft, "初始ni'hao");
  assert.equal(res.commit, undefined);

  // 3. 选词上屏（compositionEnd）一次提交完整中文
  res = imeTransition(st, { type: "compositionEnd", value: "初始你好" });
  st = res.state;
  assert.equal(st.composing, false);
  assert.equal(st.draft, "初始你好");
  assert.equal(res.commit, "初始你好");

  // 4. 普通非组合输入立即提交；外部 MCP 更新正常同步
  res = imeTransition(st, { type: "change", value: "初始你好！", isComposing: false });
  st = res.state;
  assert.equal(res.commit, "初始你好！");

  res = imeTransition(st, { type: "externalSync", value: "MCP 写入的新提示词" });
  st = res.state;
  assert.equal(st.draft, "MCP 写入的新提示词");

  // 5. 画布输入框内按 Shift / Space / Backspace / 方向键 或 IME Process(229) 必须阻断冒泡，防止被 ReactFlow 劫持
  const textareaTarget = { tagName: "TEXTAREA", isContentEditable: false };
  const divTarget = { tagName: "DIV", isContentEditable: false };
  assert.equal(shouldIsolateCanvasKeyEvent({ target: textareaTarget, key: "Shift", shiftKey: true }), true);
  assert.equal(shouldIsolateCanvasKeyEvent({ target: textareaTarget, key: " ", shiftKey: true }), true);
  assert.equal(shouldIsolateCanvasKeyEvent({ target: textareaTarget, key: "Backspace" }), true);
  assert.equal(shouldIsolateCanvasKeyEvent({ target: divTarget, key: "Process", keyCode: 229, isComposing: true }), true);
  assert.equal(shouldIsolateCanvasKeyEvent({ target: divTarget, key: "Delete", isComposing: false }), false);
});

test("tree download is available for online SSH and Mosh files and folders only", async () => {
  const store = await remoteFixture().connect();
  const file = { path: "/src/a.dat", name: "a.dat", kind: "file" };
  assert.equal(store.canDownload(file), false);
  for (const transport of ["mosh", "ssh"]) {
    store.createRemote(transport === "mosh" ? "home" : "office", transport, "/src");
    assert.equal(store.canDownload(file), false);
    await settle();
    assert.equal(store.canDownload(file), true);
    assert.equal(store.canDownload({ path: "/src/docs", kind: "directory" }), true);
    assert.equal(store.canDownload({ ...file, kind: "symlink_file" }), false);
    assert.equal(store.canDownload({ ...file, kind: "other" }), false);
    store.onDisconnected(store.space.target);
    assert.equal(store.canDownload(file), false);
  }
});

test("a Mosh folder download keeps its host across a space switch and shows the saved ZIP name", async () => {
  const s = await remoteFixture().connect();
  s.createRemote("home", "mosh", "/srv");
  await settle();
  const ipc = window.__TAURI_INTERNALS__;
  ipc.transformCallback = () => 1;
  const original = ipc.invoke;
  let resolveSave;
  ipc.invoke = async (cmd, args) => {
    if (cmd !== "download_remote") return original(cmd, args);
    assert.equal(args.target, "ssh://Ubuntu2/home");
    assert.equal(args.path, "/srv/照片 01");
    args.on_progress.onmessage({ written: 16, total: 80, skipped: 1 });
    return new Promise(resolve => { resolveSave = resolve; });
  };
  const folder = { path: "/srv/照片 01", name: "照片 01", kind: "directory" };
  const pending = s.startDownload(folder);
  assert.equal(s.download?.name, "照片 01.zip");
  assert.equal(s.download.written, 16);
  assert.equal(s.download.total, 80);
  assert.equal(s.canDownload(folder), false);
  s.switchSpace(s.spaces[0]);
  resolveSave({ name: "相册.zip", written: 80, total: 80, skipped: 1 });
  await pending;
  assert.equal(s.download.status, "done");
  assert.equal(s.download.name, "相册.zip");
  assert.equal(s.download.skipped, 1);
});

test("failed download shows the error and permits retry without reconnecting", async () => {
  const fixture = remoteFixture();
  const s = await fixture.connect();
  s.createRemote("home", "ssh", "/srv");
  await settle();
  const ipc = window.__TAURI_INTERNALS__;
  ipc.transformCallback = () => 2;
  const original = ipc.invoke;
  ipc.invoke = async (cmd, args) => {
    if (cmd !== "download_remote") return original(cmd, args);
    throw "Helper connection interrupted";
  };
  const file = { path: "/srv/media.mp4", kind: "file" };
  await s.startDownload(file);
  assert.equal(s.download.status, "failed");
  assert.match(s.download.error, /interrupted/);
  assert.equal(s.canDownload(file), true);
  assert.equal(fixture.attempts(), 1);
});

test("cancelling a download waits for cleanup and ignores late progress", async () => {
  const s = await remoteFixture().connect();
  s.createRemote("home", "mosh", "/remote");
  await settle();
  const ipc = window.__TAURI_INTERNALS__;
  ipc.transformCallback = () => 3;
  const original = ipc.invoke;
  let active, finish, cancelled;
  ipc.invoke = async (cmd, args) => {
    if (cmd === "download_remote") {
      active = args;
      return new Promise(resolve => { finish = resolve; });
    }
    if (cmd === "cancel_download") {
      cancelled = args.id;
      return;
    }
    return original(cmd, args);
  };
  const task = s.startDownload({ path: "/remote/片段.mp4", kind: "file" });
  await s.cancelDownload();
  assert.equal(cancelled, active.id);
  active.on_progress.onmessage({ written: 100, total: 200, skipped: 0 });
  assert.equal(s.download.status, "cancelling");
  assert.equal(s.downloading, true);
  finish(null);
  await task;
  assert.equal(s.download, undefined);
  assert.equal(s.downloading, false);
});

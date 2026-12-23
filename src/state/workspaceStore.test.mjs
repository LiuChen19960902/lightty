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

test("自动连接只从运行中的非系统发行版选择", () => {
  const stopped = { name: "Debian", running: false };
  const system = { name: "docker-desktop", running: true, is_system_distro: true };
  const a = { name: "A", running: true };
  const b = { name: "B", running: true, is_default: true };
  assert.equal(startupDistro([stopped, system], "Debian"), undefined);
  assert.equal(startupDistro([stopped, a, b], "Debian"), b);
  assert.equal(startupDistro([b, a], "A"), a);
  assert.equal(startupDistro([system, a], null), a);
});

test("树投影保留顺序、深度并跳过折叠的子树", () => {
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

test("监控去重，保留根目录和标签父目录，总数不超过 256", () => {
  const expanded = new Set(Array.from({ length: 300 }, (_, i) => "/r/" + i));
  const dirs = watchDirs("/r", expanded, ["/r/x", "/other/a", "/other/b"]);
  assert.equal(dirs.length, 256);
  assert.equal(new Set(dirs).size, 256);
  assert.deepEqual(dirs.slice(0, 3), ["/r", "/other", "/r/0"]);
  assert.deepEqual(watchDirs("/r", expanded, ["/r/x", "/other/a"], ["/background/tab"]), dirs);
});

test("Markdown 图片相对路径和根相对路径都留在当前令牌下", () => {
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

test("纳秒精度、干净标签重载和脏标签冲突", async () => {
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

test("仅在连接后创建首个终端，按目录新建、切换、关闭、重启时保留其他标签", async () => {
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (name) =>
        name === "spaces:Ubuntu"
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
  await store.connect({ name: "Ubuntu", running: true }, false);
  const [first] = store.terminals;
  assert.equal(first.cwd, "/saved");
  assert.equal(store.activeTerminalId, first.id);
  store.space.selected = { path: "/saved/src/main.ts", kind: "file" };
  store.newTerminal();
  assert.equal(store.terminals.length, 1);
  const second = store.terminals[0];
  assert.equal(second.cwd, "/saved/src");
  assert.notEqual(second.id, first.id);
  second.state = { kind: "exited", reason: "终端已退出" };
  store.newTerminal(second.cwd, second);
  assert.equal(store.terminals.length, 1);
  assert.notEqual(store.activeTerminalId, second.id);
  assert.equal(store.terminals[0].state.kind, "starting");
  const switching = store.connect({ name: "Debian", running: true }, false);
  assert.match(store.question.detail, /1 个终端会话/);
  store.question.answer("yes");
  await switching;
  assert.equal(store.terminals.length, 1);
  assert.equal(store.terminals[0].cwd, "/workspace");
});

test("检查器随文件打开，收起保留文档，关掉最后一个文件不影响终端", async () => {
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

test("三栏缩至 800px 仍保留至少 240px 的终端，收起两侧归还全部宽度", () => {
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

test("终端保留普通 Ctrl 组合键，仅接管指定宿主快捷键", () => {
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

test("非鼠标追踪且无选区时修正 Shift+左键起选，保留鼠标追踪绕过与已有选区扩展", () => {
  const shiftLeft = { button: 0, shiftKey: true, ctrlKey: false, metaKey: false };
  // mosh / 普通 shell 下无选区按住 Shift+左键拖拽：需剥离 shiftKey 正常起选
  assert.equal(shouldNormalizeShiftSelection(shiftLeft, "none", false), true);
  // 已有选区时：保留 Shift+单击扩展选区
  assert.equal(shouldNormalizeShiftSelection(shiftLeft, "none", true), false);
  // 开启鼠标追踪时（herdr / tmux mouse on）：保留 shiftKey 触发 xterm 原生强制选区
  for (const mode of ["x10", "vt200", "drag", "any"]) {
    assert.equal(shouldNormalizeShiftSelection(shiftLeft, mode, false), false);
  }
  // 普通左键、右键、带 Ctrl/Meta 时不改写
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, shiftKey: false }, "none", false), false);
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, button: 2 }, "none", false), false);
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, ctrlKey: true }, "none", false), false);
  assert.equal(shouldNormalizeShiftSelection({ ...shiftLeft, metaKey: true }, "none", false), false);

  // ?1003h (any) 悬停防误清选区：仅在无按键且已有选区时拦截，拖拽中或清选区后不拦截
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "any", true), true);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 1 }, "any", true), false);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "any", false), false);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "drag", true), false);
  assert.equal(shouldSuppressHoverMouseReport({ buttons: 0 }, "none", true), false);

  // 有选区时 Ctrl+C 与 Ctrl+Shift+C 均复制，无选区时不接管
  const ctrlC = { ctrlKey: true, shiftKey: false, altKey: false, metaKey: false, isComposing: false, key: "c" };
  assert.equal(shouldCopySelectionOnKey(ctrlC, true), true);
  assert.equal(shouldCopySelectionOnKey({ ...ctrlC, shiftKey: true, key: "C" }, true), true);
  assert.equal(shouldCopySelectionOnKey(ctrlC, false), false);
  assert.equal(shouldCopySelectionOnKey({ ...ctrlC, altKey: true }, true), false);
});

test("仅 Markdown 默认分栏，HTML 与图片默认纯预览", async () => {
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

test("初始回显在绑定后补额度，渲染回调按批次和定时器归还，退出后停止", async () => {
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

test("大段粘贴按 64 KiB 串行切片，二进制和 UTF-8 输入不丢字节", async () => {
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
  const utf8 = new TextEncoder().encode("汉".repeat(44000));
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

function spacesFixture() {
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
          return { status: "utf8", content: r.path, line_ending: "lf", size: 2, mtime_ns: "1" };
        return { result: "ack" };
      },
    },
  };
  return {
    saved,
    calls,
    connect: async () => {
      const store = new WorkspaceStore();
      await store.connect({ name: "Ubuntu" }, false);
      return store;
    },
  };
}

test("项目按发行版持久化，首次激活才启动，手动关空后切换不重启", async () => {
  const { saved, connect } = spacesFixture();
  saved.set("spaces:Ubuntu", "[broken");
  const store = await connect();
  const a = store.space;
  assert.equal(a.rootPath, "/workspace");
  assert.equal(a.terminals.length, 1);
  store.createSpace("/other", "工具");
  const b = store.space;
  assert.equal(b.terminals[0].cwd, "/other");
  const rename = store.renameSpace();
  store.question.answer("工具链");
  await rename;
  assert.equal(b.name, "工具链");
  assert.deepEqual(JSON.parse(saved.get("spaces:Ubuntu")), {
    spaces: [
      { rootPath: "/workspace", name: "workspace" },
      { rootPath: "/other", name: "工具链" },
    ],
    activeIndex: 1,
  });
  const restored = await connect();
  assert.equal(restored.space.name, "工具链");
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

test("项目独立保留目录、文件、终端与检查器，后台标签父目录仍受监控，关闭可取消", async () => {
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

test("后台项目迟到的文件请求只写回原项目", async () => {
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

test("实时目录更新默认跟随当前项目，锁定后仅更新终端并支持手动切换或新建", async () => {
  const { connect } = spacesFixture();
  const s = await connect(),
    a = s.space,
    t = s.terminals[0];
  t.state = { kind: "live", info: { pty_id: 42, cwd: t.cwd, shell: "/bin/bash" } };
  const e = { distro: "Ubuntu", event: "pty_cwd_changed", pty_id: 42, cwd: "/tmp/demo" };
  s.ptyCwd(t, { ...e, pty_id: 12 });
  s.ptyCwd(t, { ...e, distro: "x" });
  assert.equal(t.cwd, "/workspace");
  assert.equal(s.root, "/workspace");
  // 默认开启跟随：当前终端切换目录时自动切换项目根
  s.ptyCwd(t, e);
  assert.equal(t.cwd, "/tmp/demo");
  assert.equal(s.root, "/tmp/demo");
  // 锁定跟随：终端目录变化不再自动切换项目根
  s.toggleFollowFocus();
  assert.equal(s.space.followFocus, false);
  s.ptyCwd(t, { ...e, cwd: "/tmp/next" });
  assert.equal(t.cwd, "/tmp/next");
  assert.equal(s.root, "/tmp/demo");
  await s.navigate(t.cwd);
  assert.equal(s.root, "/tmp/next");
  s.createSpace("/tmp/sub");
  assert.equal(s.root, "/tmp/sub");
  // 后台项目的终端目录变化不影响当前项目，也不影响已锁定的原项目
  s.ptyCwd(t, { ...e, cwd: "/tmp/third" });
  assert.equal(a.rootPath, "/tmp/next");
  assert.equal(t.cwd, "/tmp/third");
  assert.equal(s.terminals[0].cwd, "/tmp/sub");
  assert.equal(oscDirectory("file://ubuntu/tmp/a%20b/%E4%B8%AD"), "/tmp/a b/中");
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
test("Herdr 焦点事件按目标自动跟随目录树，锁定后暂停并在解锁时同步，且保留已打开文件", async () => {
  const { connect } = remoteFixture();
  const s = await connect();
  await s.select({ path: "/workspace/x", kind: "file" });
  assert.equal(s.tabs.length, 1);

  // 本地 Herdr 切换空间 -> 自动切右侧目录树，保留编辑标签
  s.onHerdrFocus({
    distro: "Ubuntu",
    event: "herdr_focus_changed",
    cwd: "/tmp/demo",
    workspace_label: "demo",
  });
  assert.equal(s.root, "/tmp/demo");
  assert.equal(s.tabs.length, 1);

  // 远端目标的 Herdr 事件不干扰本地空间
  s.onHerdrFocus({
    distro: "ssh://Ubuntu/home",
    event: "herdr_focus_changed",
    cwd: "/srv/remote-proj",
    workspace_label: "remote-proj",
  });
  assert.equal(s.root, "/tmp/demo");

  // 锁定后忽略新焦点，重新开启跟随立即同步到最新焦点目录
  s.toggleFollowFocus();
  s.onHerdrFocus({
    distro: "Ubuntu",
    event: "herdr_focus_changed",
    cwd: "/tmp/locked-target",
    workspace_label: "locked-target",
  });
  assert.equal(s.root, "/tmp/demo");
  s.toggleFollowFocus();
  assert.equal(s.root, "/tmp/locked-target");

  // 切到远端空间连接成功后，自动同步远端缓存的 Herdr 焦点目录
  s.createRemote("home", "mosh");
  await settle();
  assert.equal(s.space.target, "ssh://Ubuntu/home");
  assert.equal(s.root, "/srv/remote-proj");
});
test("远程目标拒绝选项、非法用户名和超长别名", async () => {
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
test("混合项目持久化，重启只恢复本地终端，首次点选才连接，远端默认路径跟随环境", async () => {
  const f = remoteFixture(),
    s = await f.connect();
  s.createRemote(" dev@host.test ", "mosh", "", "研发");
  assert.equal(s.activeTerminal.defaultCwd, true);
  await settle();
  assert.equal(s.root, "/srv/app");
  assert.equal(s.activeTerminal.cwd, s.root);
  const snapshot = JSON.parse(f.saved.get("spaces:Ubuntu"));
  assert.deepEqual(snapshot.spaces[1], {
    name: "研发",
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
  assert.equal(restored.space.target, "ssh://Ubuntu/dev@host.test");
  await restored.listSshHosts();
  assert.equal(f.trace.at(-1).distro, "Ubuntu");
  await restored.externalTerminal();
  assert.deepEqual(f.trace.at(-1).remote, remote.remote);
  assert.equal(f.trace.at(-1).distro, "Ubuntu");
  await assert.rejects(restored.reveal("/file"), /UNC/);
});
test("连接失败与断线保留终端和脏文件，不在刷新、磁盘事件或焦点检查时重连", async () => {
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
  s.edit(file, Text.of(["修改"]));
  s.onDisconnected(s.space.target);
  await s.inspect(file);
  await s.refresh();
  s.onFsChanged({ distro: s.space.target, dirs: ["/src"], paths: [] });
  await assert.rejects(s.save(file), /远程目录未连接/);
  assert.equal(file.isDirty, true);
  assert.equal(s.activeTerminal, terminal);
  assert.equal(f.attempts(), 2);
  s.switchSpace(s.spaces[0]);
  s.switchSpace(s.spaces[1]);
  await settle();
  assert.equal(f.attempts(), 3);
  assert.equal(s.activeTerminal, terminal);
});
test("同路径跨主机编辑、保存、重命名、收藏与 FsChanged 只影响事件目标", async () => {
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
test("同主机复用文件连接，tmux 按项目空间独立分配且重启或切 SSH 后沿用，最后关闭才断开", async () => {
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
    s.question.answer("关闭");
    await pending;
    assert.equal(f.trace.filter((c) => c.cmd === "disconnect_remote").length, n);
  }
  assert.equal(s.space, s.spaces[0]);
  const host = "x".repeat(128);
  s.createRemote(host, "mosh");
  s.createRemote(host, "mosh", "/two");
  assert.equal(s.activeTerminal.remote.tmux_session, "x".repeat(62) + "-2");
});

test("Git Diff 解析器准确计算增删行数并对齐左右分栏", () => {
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

test("Git 变更视图加载状态、复用 Diff 标签且与编辑标签隔离", async () => {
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
  // 再次打开同一文件的 Diff 复用同一标签并刷新
  await s.openDiffForFile("/workspace/x");
  assert.equal(s.tabs.length, 2);
  assert.equal(diffCalls, 2);
});

test("OSC 52/9/99 解析正确解码 UTF-8，拒绝剪贴板读取查询与进度条噪音", () => {
  const b64 = Buffer.from("你好 herdr 🚀", "utf8").toString("base64");
  assert.equal(parseOsc52("c;" + b64), "你好 herdr 🚀");
  assert.equal(parseOsc52(";" + b64.slice(0, 6) + "\n" + b64.slice(6)), "你好 herdr 🚀");
  assert.equal(parseOsc52("cp;" + b64), "你好 herdr 🚀");
  assert.equal(parseOsc52("c;?"), undefined);
  assert.equal(parseOsc52("c;"), undefined);
  assert.equal(parseOsc52("bad;" + b64), undefined);
  assert.equal(parseOsc52("no-semicolon"), undefined);

  assert.deepEqual(parseOsc9("Agent finished"), { title: "Lightty", body: "Agent finished" });
  assert.equal(parseOsc9("4;1;50"), undefined);
  assert.equal(parseOsc9("   "), undefined);

  const osc99 = createOsc99Parser();
  assert.equal(osc99("i=1:d=0;Codex 完成"), undefined);
  assert.deepEqual(osc99("i=1:p=body;构建通过"), { title: "Codex 完成", body: "构建通过" });
  assert.deepEqual(
    osc99("i=2:p=body:e=1;" + Buffer.from("通知正文", "utf8").toString("base64")),
    { title: "Lightty", body: "通知正文" },
  );
});

test("Kitty Keyboard Protocol 完整编码避免 Esc 延迟与组合键丢失，同时保留缩放与 Mosh 回退", () => {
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
  // AltGr 字符输入不被劫持
  assert.equal(
    encodeTerminalKey(k({ key: "@", code: "KeyQ", ctrlKey: true, altKey: true, getModifierState: (m) => m === "AltGraph" }), 1, 0),
    undefined,
  );
  // 普通模式（如 Mosh 剥离 Kitty 协商）：保留 modifiedEnter，不污染普通 bash
  assert.equal(encodeTerminalKey(k({ key: "Enter", shiftKey: true }), 0, 0), "\x1b[13;2u");
  assert.equal(encodeTerminalKey(k({ key: "Enter", shiftKey: true }), 0, 2), "\x1b[27;2;13~");
  assert.equal(encodeTerminalKey(k({ key: "Escape" }), 0, 0), undefined);
  assert.equal(encodeTerminalKey(k({ key: "H", code: "KeyH", ctrlKey: true, shiftKey: true }), 0, 0), undefined);
  // modifyOtherKeys=2 编码扩展组合键
  assert.equal(encodeTerminalKey(k({ key: "Tab", ctrlKey: true }), 0, 2), "\x1b[27;5;9~");

  // 终端字号缩放快捷键与 Ctrl+_ (撤销) 隔离
  assert.equal(shortcut(k({ key: "=", code: "Equal", ctrlKey: true }), true), "zoom-in");
  assert.equal(shortcut(k({ key: "+", code: "Equal", ctrlKey: true, shiftKey: true }), true), "zoom-in");
  assert.equal(shortcut(k({ key: "+", code: "NumpadAdd", ctrlKey: true }), false), "zoom-in");
  assert.equal(shortcut(k({ key: "-", code: "Minus", ctrlKey: true }), true), "zoom-out");
  assert.equal(shortcut(k({ key: "_", code: "Minus", ctrlKey: true, shiftKey: true }), true), undefined);
  assert.equal(shortcut(k({ key: "0", code: "Digit0", ctrlKey: true }), true), "zoom-reset");
  assert.equal(shortcut(k({ key: "0", code: "Numpad0", ctrlKey: true }), false), "zoom-reset");
});

test("终端字号缩放受上下限约束并持久化到 localStorage", () => {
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

test("本地服务预览仅允许本机环回地址，支持端口简写、标签复用且不污染文件监控", async () => {
  assert.equal(normalizeLocalServiceUrl("5173"), "http://127.0.0.1:5173/");
  assert.equal(normalizeLocalServiceUrl(":3000/docs?a=1"), "http://127.0.0.1:3000/docs?a=1");
  assert.equal(normalizeLocalServiceUrl("localhost:8080"), "http://localhost:8080/");
  assert.equal(normalizeLocalServiceUrl("https://localhost:8443/app"), "https://localhost:8443/app");
  assert.equal(normalizeLocalServiceUrl("[::1]:8000"), "http://[::1]:8000/");
  assert.equal(isLocalServiceUrl("http://localhost:5173/"), true);
  assert.equal(isLocalServiceUrl("http://127.0.0.1:3000/api"), true);
  assert.equal(isLocalServiceUrl("https://example.com/"), false);
  assert.equal(servicePreviewLabel("http://localhost:5173/docs"), "localhost:5173/docs");
  assert.equal(servicePreviewLabel(""), "服务预览");
  for (const bad of ["", "0", "70000", "https://example.com", "javascript:alert(1)", "http://u:p@localhost:3000"]) {
    assert.throws(() => normalizeLocalServiceUrl(bad));
  }

  const f = spacesFixture();
  const s = await f.connect();
  const blank = s.openServicePreview();
  assert.equal(blank.service.url, "");
  assert.equal(s.active, blank);
  // 传入本地 URL 复用空白标签并记录最近访问
  const loaded = s.openServicePreview("5173");
  assert.equal(loaded, blank);
  assert.equal(loaded.service.url, "http://127.0.0.1:5173/");
  assert.deepEqual(s.recentServiceUrls, ["http://127.0.0.1:5173/"]);
  const beforeNonce = loaded.service.nonce;
  // 重复打开同一 URL 复用并刷新
  assert.equal(s.openServicePreview("http://127.0.0.1:5173/"), loaded);
  assert.equal(loaded.service.nonce, beforeNonce + 1);
  // 打开另一端口新增独立标签
  const second = s.openServicePreview("localhost:3000");
  assert.notEqual(second, loaded);
  assert.equal(s.space.tabs.length, 2);
  // 触发刷新并确认不会把 service:// 或 http:// 路径送进 sync_watches
  await s.refresh();
  const watchCalls = f.calls.filter((r) => r?.op === "sync_watches");
  assert.equal(watchCalls.length > 0, true);
  for (const call of watchCalls) {
    for (const dir of call.dirs) {
      assert.equal(dir.startsWith("/"), true, `unexpected watched dir: ${dir}`);
    }
  }
});

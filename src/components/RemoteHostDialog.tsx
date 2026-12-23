import { useLayoutEffect, useRef, useState } from "react";
import { Check, Network, X } from "lucide-react";
import type { Remote, SshHost } from "../types/domain";
import type { WorkspaceStore } from "../state/workspaceStore";

export function RemoteHostDialog({ store }: { store: WorkspaceStore }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [hosts, setHosts] = useState<SshHost[]>([]);
  const [mosh, setMosh] = useState<boolean>();
  const [host, setHost] = useState("");
  const [transport, setTransport] = useState<Remote["transport"]>("mosh");
  const [path, setPath] = useState("");
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    dialog.current!.showModal();
    store
      .listSshHosts()
      .then(({ hosts, mosh_available }) => {
        setHosts(hosts);
        setMosh(mosh_available);
        if (!mosh_available) setTransport("ssh");
      })
      .catch(() => {
        setMosh(false);
        setTransport("ssh");
        setError("无法读取 SSH 配置，请手动输入主机。");
      });
  }, [store]);
  function cancel() {
    store.remoteDialog = false;
    store.changed();
  }
  return (
    <dialog ref={dialog} className="remote-dialog" aria-labelledby="remote-title" onCancel={cancel}>
      <header>
        <strong id="remote-title">连接 SSH / Mosh 主机</strong>
        <button aria-label="关闭对话框" onClick={cancel}>
          <X />
        </button>
      </header>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          try {
            store.createRemote(host, transport, path, name);
          } catch (err) {
            setError(err instanceof Error ? err.message : String(err));
          }
        }}
      >
        <div className="remote-source">
          <span>{store.ready!.distro} · ~/.ssh/config</span>
          <span>{mosh === undefined ? "正在读取…" : hosts.length + " 台主机"}</span>
        </div>
        {!!hosts.length && (
          <div className="remote-hosts">
            {hosts.map((h) => (
              <button
                key={h.alias}
                type="button"
                aria-pressed={host === h.alias}
                onClick={() => {
                  setHost(h.alias);
                  setError("");
                }}
              >
                <Network />
                <strong>{h.alias}</strong>
                <span>{[h.user, h.port].filter(Boolean).join(" · ")}</span>
                {host === h.alias && <Check />}
              </button>
            ))}
          </div>
        )}
        <label>
          SSH 主机
          <input
            autoFocus
            value={host}
            onChange={(e) => setHost(e.target.value)}
            spellCheck={false}
            placeholder="别名或 user@host"
            required
          />
        </label>
        <div className="remote-protocol" role="group" aria-label="终端协议">
          <span>终端协议</span>
          <button
            type="button"
            disabled={mosh === false}
            aria-pressed={transport === "mosh"}
            onClick={() => setTransport("mosh")}
          >
            Mosh + tmux
          </button>
          <button type="button" aria-pressed={transport === "ssh"} onClick={() => setTransport("ssh")}>
            SSH
          </button>
          {mosh === false && <small>未检测到 Mosh</small>}
        </div>
        <label>
          远端目录
          <input
            value={path}
            onChange={(e) => setPath(e.target.value)}
            spellCheck={false}
            placeholder="留空则使用远端 $HOME"
          />
        </label>
        <label>
          项目名称
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={host.trim() || "默认使用主机名"}
          />
        </label>
        {error && <div role="alert">{error}</div>}
        <footer>
          <button type="button" onClick={cancel}>
            取消
          </button>
          <button className="primary" disabled={!host.trim() || mosh === undefined}>
            连接主机
          </button>
        </footer>
      </form>
    </dialog>
  );
}

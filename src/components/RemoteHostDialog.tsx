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
  const { t } = store;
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
        setError(store.t.failedReadSshConfig);
      });
  }, [store]);
  function cancel() {
    store.remoteDialog = false;
    store.changed();
  }
  return (
    <dialog ref={dialog} className="remote-dialog" aria-labelledby="remote-title" onCancel={cancel}>
      <header>
        <strong id="remote-title">{t.connectSshMoshHost}</strong>
        <button aria-label={t.closeDialog} onClick={cancel}>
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
          <span>{mosh === undefined ? t.loading : t.hostCount(hosts.length)}</span>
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
          {t.sshHost}
          <input
            autoFocus
            value={host}
            onChange={(e) => setHost(e.target.value)}
            spellCheck={false}
            placeholder={t.sshHostPlaceholder}
            required
          />
        </label>
        <div className="remote-protocol" role="group" aria-label={t.terminalProtocol}>
          <span>{t.protocol}</span>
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
          {mosh === false && <small>{t.moshNotFound}</small>}
        </div>
        <label>
          {t.remoteDirectory}
          <input
            value={path}
            onChange={(e) => setPath(e.target.value)}
            spellCheck={false}
            placeholder={t.remoteDirectoryPlaceholder}
          />
        </label>
        <label>
          {t.projectName}
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={host.trim() || t.remoteNamePlaceholder}
          />
        </label>
        {error && <div role="alert">{error}</div>}
        <footer>
          <button type="button" onClick={cancel}>
            {t.cancel}
          </button>
          <button className="primary" disabled={!host.trim() || mosh === undefined}>
            {t.connect}
          </button>
        </footer>
      </form>
    </dialog>
  );
}

import { basename, extension } from "../state/workspaceStore";

type FolderPalette = { back: string; front: string; accent: string };

const DEFAULT_FOLDER: FolderPalette = { back: "#3b82f6", front: "#60a5fa", accent: "#bfdbfe" };

function folderPalette(name: string): FolderPalette {
  const n = name.toLowerCase();
  if (["src", "crates", "lib", "app", "packages", "core"].includes(n))
    return { back: "#059669", front: "#34d399", accent: "#a7f3d0" };
  if (["components", "ui", "views", "pages", "screens", "terminal", "editor", "preview"].includes(n))
    return { back: "#0284c7", front: "#38bdf8", accent: "#bae6fd" };
  if (["scripts", "bin", "tools", "cli"].includes(n))
    return { back: "#d97706", front: "#fbbf24", accent: "#fde68a" };
  if (["test", "tests", "__tests__", "spec", "e2e"].includes(n))
    return { back: "#16a34a", front: "#4ade80", accent: "#bbf7d0" };
  if (["assets", "images", "img", "public", "static", "media", "icons", "fonts"].includes(n))
    return { back: "#7c3aed", front: "#a78bfa", accent: "#ddd6fe" };
  if (["styles", "css", "theme", "themes"].includes(n))
    return { back: "#db2777", front: "#f472b6", accent: "#fbcfe8" };
  if ([".git", ".github", ".gitlab"].includes(n))
    return { back: "#ea580c", front: "#fb923c", accent: "#fed7aa" };
  if ([".agents", ".gemini", ".claude", ".codex", ".pi", ".audit", ".vscode"].includes(n))
    return { back: "#4f46e5", front: "#818cf8", accent: "#c7d2fe" };
  if (["dist", "dist-win", "build", "target", "out", "node_modules", ".cache", "_research"].includes(n))
    return { back: "#52525b", front: "#71717a", accent: "#a1a1aa" };
  if (["docs", "doc", "notes", "state", "types"].includes(n))
    return { back: "#2563eb", front: "#60a5fa", accent: "#bfdbfe" };
  return DEFAULT_FOLDER;
}

export function FolderTypeIcon({ name, open }: { name: string; open: boolean }) {
  const { back, front, accent } = folderPalette(name);
  if (open) {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path
          d="M1.5 3.6c0-.6.5-1.1 1.1-1.1h3.2c.35 0 .68.16.88.45l.72 1.05h6c.6 0 1.1.5 1.1 1.1v1.4H1.5V3.6z"
          fill={back}
        />
        <rect x="2.6" y="4.9" width="10.8" height="2.2" rx="0.6" fill={accent} opacity="0.82" />
        <path
          d="M1.1 6.7c-.12-.52.27-1 .8-1h12.2c.53 0 .92.48.8 1l-1.15 5.65c-.1.48-.52.82-1.01.82H3.26c-.49 0-.91-.34-1.01-.82L1.1 6.7z"
          fill={front}
        />
      </svg>
    );
  }
  return (
    <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
      <path
        d="M1.5 3.6c0-.6.5-1.1 1.1-1.1h3.2c.35 0 .68.16.88.45l.72 1.05h6c.6 0 1.1.5 1.1 1.1v1.6H1.5V3.6z"
        fill={back}
      />
      <rect x="1.5" y="5.1" width="13" height="8.1" rx="1.4" fill={front} />
      <path d="M2.6 5.6h10.8" stroke={accent} strokeWidth="0.8" strokeLinecap="round" opacity="0.55" />
    </svg>
  );
}

function BadgeIcon({ bg, fg, text, fontSize = 6.6 }: { bg: string; fg: string; text: string; fontSize?: number }) {
  return (
    <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
      <rect x="1.5" y="1.5" width="13" height="13" rx="2.6" fill={bg} />
      <text
        x="8"
        y="10.7"
        textAnchor="middle"
        fill={fg}
        fontSize={fontSize}
        fontWeight="700"
        fontFamily="system-ui, -apple-system, 'Segoe UI', sans-serif"
        letterSpacing="-0.25"
      >
        {text}
      </text>
    </svg>
  );
}

function SheetIcon({ fill, fold, lines }: { fill: string; fold: string; lines?: string }) {
  return (
    <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
      <path d="M3 1.75c0-.41.34-.75.75-.75h5.8L13 4.45v9.8c0 .41-.34.75-.75.75h-8.5A.75.75 0 0 1 3 14.25V1.75z" fill={fill} />
      <path d="M9.55 1v2.7c0 .41.34.75.75.75H13L9.55 1z" fill={fold} />
      {lines && (
        <path
          d="M5 7.4h6M5 9.7h6M5 12h4"
          stroke={lines}
          strokeWidth="1.1"
          strokeLinecap="round"
        />
      )}
    </svg>
  );
}

export function FileIcon({ path }: { path: string }) {
  const name = basename(path).toLowerCase();
  const ext = extension(path);

  // Match special filenames first
  if (name === "cargo.toml" || name === "cargo.lock") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M8 1.6 13.4 4.7v6.6L8 14.4 2.6 11.3V4.7L8 1.6z" fill={name.endsWith(".lock") ? "#8b634b" : "#dd6b39"} />
        <path d="M8 1.6 13.4 4.7 8 7.8 2.6 4.7 8 1.6z" fill="#f59e6c" opacity="0.65" />
        <path d="M8 7.8v6.6" stroke="#18181b" strokeWidth="1" opacity="0.35" />
      </svg>
    );
  }
  if (name === "package.json") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M8 1.5 13.6 4.75v6.5L8 14.5 2.4 11.25v-6.5L8 1.5z" fill="#22a559" />
        <path d="M5.6 5.6v4.8l2.4 1.3 2.4-1.3V5.6L8 4.3 5.6 5.6z" fill="#ffffff" opacity="0.92" />
      </svg>
    );
  }
  if (name.startsWith("dockerfile") || name.startsWith("docker-compose")) {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="2.2" y="8" width="11.6" height="4.8" rx="1.8" fill="#2496ed" />
        <rect x="3.4" y="5.6" width="2.1" height="1.9" rx="0.3" fill="#38bdf8" />
        <rect x="6.1" y="5.6" width="2.1" height="1.9" rx="0.3" fill="#38bdf8" />
        <rect x="8.8" y="5.6" width="2.1" height="1.9" rx="0.3" fill="#38bdf8" />
        <rect x="6.1" y="3.3" width="2.1" height="1.9" rx="0.3" fill="#7dd3fc" />
      </svg>
    );
  }
  if (name === ".gitignore" || name === ".gitattributes" || name === ".gitmodules") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="2.3" y="2.3" width="11.4" height="11.4" rx="2.4" transform="rotate(45 8 8)" fill="#f05032" />
        <circle cx="8" cy="5.4" r="1.15" fill="#fff" />
        <circle cx="8" cy="10.7" r="1.15" fill="#fff" />
        <circle cx="10.6" cy="8" r="1.1" fill="#fff" />
        <path d="M8 6.4v3.2M8 6.7l1.9 1.1" stroke="#fff" strokeWidth="1.1" strokeLinecap="round" />
      </svg>
    );
  }
  if (name === ".env" || name.startsWith(".env.")) {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.8" y="2.5" width="12.4" height="11" rx="2.3" fill="#eab308" />
        <circle cx="6.2" cy="8" r="1.8" fill="none" stroke="#18181b" strokeWidth="1.4" />
        <path d="M8 8h4.2M10.8 8v1.6" stroke="#18181b" strokeWidth="1.4" strokeLinecap="round" />
      </svg>
    );
  }
  if (name.endsWith(".lock") || name.endsWith("-lock.json") || name.endsWith("-lock.yaml")) {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M5.2 7V5.4a2.8 2.8 0 0 1 5.6 0V7" fill="none" stroke="#9ca3af" strokeWidth="1.5" strokeLinecap="round" />
        <rect x="3.2" y="6.8" width="9.6" height="7" rx="1.7" fill="#71717a" />
        <circle cx="8" cy="10.2" r="1.1" fill="#e4e4e7" />
      </svg>
    );
  }

  // Languages and common file types
  if (ext === "ts" || ext === "mts" || ext === "cts") return <BadgeIcon bg="#3178c6" fg="#ffffff" text="TS" />;
  if (ext === "js" || ext === "mjs" || ext === "cjs") return <BadgeIcon bg="#e8c547" fg="#18181b" text="JS" />;
  if (ext === "tsx" || ext === "jsx") {
    const color = ext === "tsx" ? "#38bdf8" : "#facc15";
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="1.5" fill={color} />
        <ellipse cx="8" cy="8" rx="6.2" ry="2.4" fill="none" stroke={color} strokeWidth="1.15" />
        <ellipse cx="8" cy="8" rx="6.2" ry="2.4" transform="rotate(60 8 8)" fill="none" stroke={color} strokeWidth="1.15" />
        <ellipse cx="8" cy="8" rx="6.2" ry="2.4" transform="rotate(120 8 8)" fill="none" stroke={color} strokeWidth="1.15" />
      </svg>
    );
  }
  if (ext === "rs") return <BadgeIcon bg="#de5d35" fg="#ffffff" text="RS" />;
  if (ext === "py" || ext === "pyi" || ext === "ipynb") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M8 2C5.7 2 5.9 3 5.9 3v1.6h3.2v.6H4.6C3.2 5.2 2.4 6.2 2.4 8s.8 2.8 2.2 2.8h1V9.3c0-1 .8-1.9 1.9-1.9h3.1c.9 0 1.6-.7 1.6-1.6V3.6C12.2 2.4 10.6 2 8 2z" fill="#3776ab" />
        <path d="M8 14c2.3 0 2.1-1 2.1-1v-1.6H6.9v-.6h4.5c1.4 0 2.2-1 2.2-2.8s-.8-2.8-2.2-2.8h-1v1.5c0 1-.8 1.9-1.9 1.9H5.4c-.9 0-1.6.7-1.6 1.6v2.2C3.8 13.6 5.4 14 8 14z" fill="#ffd343" />
        <circle cx="6.8" cy="3.6" r="0.65" fill="#fff" />
        <circle cx="9.2" cy="12.4" r="0.65" fill="#18181b" />
      </svg>
    );
  }
  if (ext === "go") return <BadgeIcon bg="#00add8" fg="#ffffff" text="GO" />;
  if (ext === "vue") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M1.6 3h2.6L8 9.6 11.8 3h2.6L8 13.8 1.6 3z" fill="#42b883" />
        <path d="M4.2 3h2.3L8 5.7 9.5 3h2.3L8 9.6 4.2 3z" fill="#35495e" />
      </svg>
    );
  }
  if (ext === "html" || ext === "htm") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M2.4 2h11.2l-1 10.4L8 14.2l-4.6-1.8L2.4 2z" fill="#e44d26" />
        <path d="M6.4 6.1 4.6 8l1.8 1.9M9.6 6.1 11.4 8l-1.8 1.9" fill="none" stroke="#fff" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  }
  if (ext === "css" || ext === "scss" || ext === "sass" || ext === "less") {
    const bg = ext === "css" ? "#264de4" : "#c6538c";
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M2.4 2h11.2l-1 10.4L8 14.2l-4.6-1.8L2.4 2z" fill={bg} />
        <path d="M6.5 4.8 5.6 11M10.4 4.8 9.5 11M4.8 6.8h6.4M4.4 9.2h6.4" stroke="#fff" strokeWidth="1.2" strokeLinecap="round" />
      </svg>
    );
  }
  if (ext === "json" || ext === "jsonc") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path
          d="M6.2 2.8c-1.1 0-1.6.6-1.6 1.6v1.9c0 .7-.4 1.2-1.1 1.7.7.5 1.1 1 1.1 1.7v1.9c0 1 .5 1.6 1.6 1.6M9.8 2.8c1.1 0 1.6.6 1.6 1.6v1.9c0 .7.4 1.2 1.1 1.7-.7.5-1.1 1-1.1 1.7v1.9c0 1-.5 1.6-1.6 1.6"
          fill="none"
          stroke="#f5c542"
          strokeWidth="1.6"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (ext === "md" || ext === "mdx" || ext === "markdown") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.5" y="3" width="13" height="10" rx="2" fill="#3b82f6" />
        <path
          d="M3.8 10.5V5.7l2 2.4 2-2.4v4.8M11 5.6v4.6m0 0-1.5-1.6m1.5 1.6 1.5-1.6"
          fill="none"
          stroke="#ffffff"
          strokeWidth="1.3"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (ext === "toml" || ext === "yaml" || ext === "yml" || ext === "ini" || ext === "conf" || ext === "xml") {
    const color = ext === "toml" ? "#9ca3af" : ext === "xml" ? "#f97316" : "#ec4899";
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.8" y="2.2" width="12.4" height="11.6" rx="2.4" fill={color} opacity="0.2" />
        <path
          d="M4.2 5.3h7.6M4.2 8h7.6M4.2 10.7h7.6"
          stroke={color}
          strokeWidth="1.35"
          strokeLinecap="round"
        />
        <circle cx="6.2" cy="5.3" r="1.2" fill={color} />
        <circle cx="9.8" cy="8" r="1.2" fill={color} />
        <circle cx="7" cy="10.7" r="1.2" fill={color} />
      </svg>
    );
  }
  if (["sh", "bash", "zsh", "fish", "ps1", "bat", "cmd", "bashrc", "zshrc", "profile"].includes(ext)) {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.5" y="2.4" width="13" height="11.2" rx="2.2" fill="#10b981" />
        <path d="M4.4 6 6.8 8 4.4 10M8.2 10.2h3.2" fill="none" stroke="#ffffff" strokeWidth="1.45" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  }
  if (ext === "sql" || ext === "db" || ext === "sqlite" || ext === "sqlite3") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <ellipse cx="8" cy="4.2" rx="4.8" ry="1.9" fill="#38bdf8" />
        <path d="M3.2 4.2v7.6c0 1.05 2.15 1.9 4.8 1.9s4.8-.85 4.8-1.9V4.2" fill="#0284c7" />
        <path d="M3.2 8c0 1.05 2.15 1.9 4.8 1.9s4.8-.85 4.8-1.9" fill="none" stroke="#bae6fd" strokeWidth="1" />
      </svg>
    );
  }
  if (ext === "svg") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.6" y="1.6" width="12.8" height="12.8" rx="2.6" fill="#f59e0b" />
        <path d="M4.2 11.4C4.2 7.2 7.2 4.6 11.6 4.6" fill="none" stroke="#ffffff" strokeWidth="1.4" strokeLinecap="round" />
        <circle cx="4.2" cy="11.4" r="1.4" fill="#ffffff" />
        <circle cx="11.6" cy="4.6" r="1.4" fill="#ffffff" />
        <circle cx="11.4" cy="11.2" r="1.2" fill="#fef3c7" />
      </svg>
    );
  }
  if (["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"].includes(ext)) {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.6" y="2.4" width="12.8" height="11.2" rx="2.2" fill="#8b5cf6" />
        <circle cx="5.4" cy="6" r="1.35" fill="#fde68a" />
        <path d="M2.6 12.2 6 8.4l2.4 2.4 2.1-2.6 2.9 4H2.6z" fill="#e9d5ff" />
      </svg>
    );
  }
  if (ext === "pdf") return <BadgeIcon bg="#dc2626" fg="#ffffff" text="PDF" fontSize={5.4} />;
  if (ext === "xlsx" || ext === "xls" || ext === "csv" || ext === "tsv") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.8" y="2" width="12.4" height="12" rx="2.2" fill="#16a34a" />
        <path d="M1.8 6h12.4M1.8 9.6h12.4M6.2 6v8M10.2 6v8" stroke="#dcfce7" strokeWidth="1" opacity="0.85" />
      </svg>
    );
  }
  if (ext === "zip" || ext === "tar" || ext === "gz" || ext === "tgz" || ext === "7z" || ext === "rar") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="2.2" y="2" width="11.6" height="12" rx="2.2" fill="#b45309" />
        <path d="M8 2v10" stroke="#fde68a" strokeWidth="1.6" strokeDasharray="1.4 1.4" />
        <rect x="6.6" y="9.8" width="2.8" height="2.4" rx="0.6" fill="#fef3c7" />
      </svg>
    );
  }
  if (ext === "exe" || ext === "msi" || ext === "lnk" || ext === "dll") {
    return (
      <svg className="ft-icon" viewBox="0 0 16 16" aria-hidden="true">
        <rect x="1.8" y="2.4" width="12.4" height="11.2" rx="2.2" fill="#2563eb" />
        <path d="M1.8 5.4h12.4" stroke="#93c5fd" strokeWidth="1.1" />
        <circle cx="4" cy="3.9" r="0.65" fill="#fff" />
        <circle cx="5.9" cy="3.9" r="0.65" fill="#fff" />
      </svg>
    );
  }
  if (ext === "txt" || ext === "log" || ext === "doc" || ext === "docx") {
    return <SheetIcon fill="#475569" fold="#94a3b8" lines="#e2e8f0" />;
  }

  return <SheetIcon fill="#52525b" fold="#a1a1aa" lines="#d4d4d8" />;
}

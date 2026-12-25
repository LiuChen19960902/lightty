#!/usr/bin/env python3
"""rail: 右侧翻译栏。

写中文 -> 译成英文 -> 追加到当前聚焦的 pane 的输入框，不发送。
它是普通 split pane：可以移动、缩放，不会盖住 agent 的输入框。
翻译沿用 polyglot-translate；前面几轮的（草稿 -> 译文）通过 POLYGLOT_HISTORY 当多轮 messages 传进去。
"""

from __future__ import annotations

import json
import os
import pwd
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import termios
import threading
import time
import tty
import unicodedata
from pathlib import Path

PLUGIN_ID = "finecat.rail"
ENTRYPOINT = "rail"


def resolve_translate_bin(
    env: dict[str, str] | os._Environ[str] | None = None,
    base_dir: Path | None = None,
) -> str:
    """解析翻译后端路径：显式 RAIL_TRANSLATE_BIN > 插件内置脚本 > PATH 查找。"""
    source = os.environ if env is None else env
    override = source.get("RAIL_TRANSLATE_BIN", "").strip()
    if override:
        return override
    root = Path(base_dir) if base_dir is not None else Path(__file__).resolve().parent
    bundled = root / "polyglot-translate"
    if bundled.is_file() and os.access(bundled, os.X_OK):
        return str(bundled)
    found = shutil.which("polyglot-translate", path=source.get("PATH"))
    if found:
        return found
    return str(bundled)


TRANSLATE_BIN = resolve_translate_bin()
TARGET_LANGUAGE = os.environ.get("RAIL_LANGUAGE", "EN-US")
HISTORY_ROUNDS = int(os.environ.get("RAIL_HISTORY_ROUNDS", "5"))
AGENT_CONTEXT_CHARS = int(os.environ.get("RAIL_AGENT_CONTEXT_CHARS", "2000"))
SHOW_ROUNDS = int(os.environ.get("RAIL_SHOW_ROUNDS", "30"))
AUTO_REPLY = os.environ.get("RAIL_AUTO_REPLY", "1") == "1"
AUTO_CARD = os.environ.get("RAIL_AUTO_CARD", "1") == "1"
REPLY_POLL_SECONDS = float(os.environ.get("RAIL_REPLY_POLL_SECONDS", "3.0"))
REPLY_MAX_RETRIES = 3
TRANSLATE_TIMEOUT = float(os.environ.get("RAIL_TRANSLATE_TIMEOUT", "180"))
POLL_SECONDS = float(os.environ.get("RAIL_POLL_SECONDS", "2.0"))
WIDTH_RATIO = float(os.environ.get("RAIL_WIDTH_RATIO", "0.30"))
MAX_WIDTH = int(os.environ.get("RAIL_MAX_WIDTH", "96"))
SCROLL_LINES = int(os.environ.get("RAIL_SCROLL_LINES", "5"))
DEBUG = os.environ.get("RAIL_DEBUG", "") == "1"

SUPPORTED_REPLY_AGENTS = ("pi", "claude", "codex", "agy")
AGENT_ALIASES = {
    "claude-code": "claude",
    "antigravity": "agy",
    "antigravity-cli": "agy",
    "antigravity_cli": "agy",
}
_PROC_AGENT_CACHE: dict[str, tuple[float, str]] = {}
_HAN_RE = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\U00020000-\U0002ebef]")
_ASCII_LETTER_RE = re.compile(r"[A-Za-z]")


def is_english_only_reply(text: str) -> bool:
    """自动翻译前检查：有英文字母且不含中文汉字才自动翻译（不限标点符号）。"""
    return bool(_ASCII_LETTER_RE.search(text)) and not bool(_HAN_RE.search(text))


# --- herdr ---------------------------------------------------------------


def herdr_bin() -> str:
    return os.environ.get("HERDR_BIN_PATH") or shutil.which("herdr") or "herdr"


def herdr_run(*args: str, timeout: float | None = None) -> subprocess.CompletedProcess:
    return subprocess.run([herdr_bin(), *args], capture_output=True, text=True, timeout=timeout)


def herdr_json(*args: str) -> dict:
    done = herdr_run(*args)
    if done.returncode != 0:
        raise RuntimeError((done.stderr or done.stdout).strip() or "herdr failed")
    try:
        return json.loads(done.stdout)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"herdr {' '.join(args)}: {exc}") from exc


def pane_info(pane_id: str) -> dict:
    if not pane_id:
        return {}
    try:
        result = herdr_json("pane", "get", pane_id).get("result") or {}
    except RuntimeError:
        return {}
    return result.get("pane") or {}


def pane_process_info(pane_id: str) -> dict:
    if not pane_id:
        return {}
    try:
        result = herdr_json("pane", "process-info", "--pane", pane_id).get("result") or {}
    except RuntimeError:
        return {}
    return result.get("process_info") or {}


def list_panes() -> list[dict]:
    try:
        result = herdr_json("pane", "list").get("result") or {}
    except RuntimeError:
        return []
    return result.get("panes") or []


def send_text(pane_id: str, text: str) -> str:
    """把文字追加到 pane 的输入框。返回空字符串表示成功。"""
    if not pane_id:
        return "没有目标 pane"
    done = herdr_run("pane", "send-text", pane_id, text)
    if done.returncode != 0:
        return (done.stderr or done.stdout).strip() or "写入失败"
    return ""


def context_json() -> dict:
    raw = os.environ.get("HERDR_PLUGIN_CONTEXT_JSON", "")
    try:
        data = json.loads(raw) if raw else {}
    except json.JSONDecodeError:
        return {}
    return data if isinstance(data, dict) else {}


def focused_from_context() -> str:
    data = context_json()
    for key in ("pane_id", "focused_pane_id"):
        value = data.get(key)
        if isinstance(value, str) and value:
            return value
    for key in ("focused_pane", "pane"):
        value = data.get(key)
        if isinstance(value, dict) and isinstance(value.get("pane_id"), str):
            return value["pane_id"]
    return ""


def focused_pane() -> str:
    hint = os.environ.get("HERDR_PANE_ID", "")
    if hint and pane_info(hint):
        return hint
    hint = focused_from_context()
    if hint and pane_info(hint):
        return hint
    try:
        result = herdr_json("pane", "current").get("result") or {}
    except RuntimeError:
        return ""
    return (result.get("pane") or {}).get("pane_id", "")


# --- state ---------------------------------------------------------------


def state_dir() -> Path:
    raw = os.environ.get("HERDR_PLUGIN_STATE_DIR", "")
    path = Path(raw) if raw else Path.home() / ".local/state/herdr-rail"
    path.mkdir(parents=True, exist_ok=True)
    try:
        os.chmod(path, 0o700)
    except OSError:
        pass
    return path


def tab_key(workspace: str, tab: str) -> str:
    raw = f"{workspace}-{tab}".strip("-") or "tab"
    return re.sub(r"[^A-Za-z0-9_.-]+", "-", raw).strip("-") or "tab"


def state_path(key: str) -> Path:
    folder = state_dir() / "tabs"
    folder.mkdir(parents=True, exist_ok=True)
    return folder / f"{key}.json"


def load_state(key: str) -> dict:
    try:
        data = json.loads(state_path(key).read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return {}
    return data if isinstance(data, dict) else {}


def save_state(key: str, data: dict) -> None:
    path = state_path(key)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
    try:
        os.chmod(tmp, 0o600)
    except OSError:
        pass
    tmp.replace(path)


def clear_state(key: str) -> None:
    try:
        state_path(key).unlink()
    except OSError:
        pass


def draft_path(target: str) -> Path:
    folder = state_dir() / "drafts"
    folder.mkdir(parents=True, exist_ok=True)
    return folder / f"{tab_key('', target)}.json"


def load_draft(target: str) -> tuple[str, int, str]:
    try:
        data = json.loads(draft_path(target).read_text(encoding="utf-8"))
        draft = str(data["draft"])
        cursor = max(0, min(int(data.get("cursor", len(draft))), len(draft)))
        return draft, cursor, str(data.get("translation", ""))
    except (OSError, ValueError, TypeError, KeyError):
        return "", 0, ""


def save_draft(target: str, draft: str, cursor: int, translation: str = "") -> None:
    if not target:
        return
    path = draft_path(target)
    if not draft and not translation:
        path.unlink(missing_ok=True)
        return
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps({"draft": draft, "cursor": cursor, "translation": translation}, ensure_ascii=False), encoding="utf-8")
    os.chmod(tmp, 0o600)
    tmp.replace(path)


def history_path() -> Path:
    return state_dir() / "history.jsonl"


def append_history(
    target: str, draft: str, translation: str, kind: str = "user", reply_id: str = ""
) -> None:
    record = {
        "ts": time.time(),
        "target": target,
        "kind": kind,
        "reply_id": reply_id,
        "draft": draft,
        "translation": translation,
    }
    try:
        with history_path().open("a", encoding="utf-8") as handle:
            handle.write(json.dumps(record, ensure_ascii=False) + "\n")
        os.chmod(history_path(), 0o600)
    except OSError:
        pass


def clear_history(target: str) -> None:
    """写入清屏标记：隐藏此前记录，但不物理删除历史文件。"""
    if target:
        append_history(target, "", "", kind="clear")


def recent_history(target: str, rounds: int, user_only: bool = False) -> list[dict]:
    if rounds <= 0:
        return []
    try:
        lines = history_path().read_text(encoding="utf-8").splitlines()
    except OSError:
        return []
    picked: list[dict] = []
    for line in reversed(lines):
        try:
            record = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(record, dict) or record.get("target") != target:
            continue
        if record.get("kind") == "clear":
            break
        if user_only and record.get("kind") != "user":
            continue
        picked.append(record)
        if len(picked) >= rounds:
            break
    picked.reverse()
    return picked


def last_ai_reply_id(target: str) -> str:
    for record in reversed(recent_history(target, 50)):
        if record.get("kind") == "ai":
            return str(record.get("reply_id", ""))
    return ""


def last_card_id(target: str) -> str:
    for record in reversed(recent_history(target, 50)):
        if record.get("kind") == "card":
            return str(record.get("reply_id", ""))
    return ""


def tail_jsonl(path: str, nbytes: int = 262144) -> list[dict]:
    try:
        with open(path, "rb") as handle:
            handle.seek(0, os.SEEK_END)
            size = handle.tell()
            handle.seek(max(0, size - nbytes))
            data = handle.read()
    except OSError:
        return []
    lines = data.split(b"\n")
    if size > nbytes:
        lines = lines[1:]
    entries = []
    for line in lines:
        if not line.strip():
            continue
        try:
            entry = json.loads(line)
        except (json.JSONDecodeError, UnicodeDecodeError):
            continue
        if isinstance(entry, dict):
            entries.append(entry)
    return entries


def _iter_tail_entries(path: str, windows: tuple[int, ...] = (262144, 1048576, 4194304)):
    try:
        size = os.path.getsize(path)
    except OSError:
        return
    if size <= 0:
        return
    for nbytes in windows:
        yield tail_jsonl(path, nbytes=nbytes)
        if size <= nbytes:
            break


def normalize_agent_name(name: str | None) -> str:
    raw = (name or "").strip().lower()
    return AGENT_ALIASES.get(raw, raw)


def _proc_tokens(proc: dict) -> tuple[str, str, str]:
    name = str(proc.get("name") or "").strip().lower()
    argv = proc.get("argv") or []
    argv0 = os.path.basename(str(argv[0])).strip().lower() if argv else ""
    cmdline = str(proc.get("cmdline") or "").strip().lower()
    return name, argv0, cmdline


def _match_agent_from_procs(procs: list[dict]) -> str:
    for proc in procs:
        name, argv0, _ = _proc_tokens(proc)
        for token in (name, argv0):
            if token in ("agy", "agy-bin", "antigravity", "antigravity-cli"):
                return "agy"
            if token in ("claude", "claude-code"):
                return "claude"
            if token == "codex":
                return "codex"
            if token == "pi":
                return "pi"
    return ""


def _find_agent_procs(procs: list[dict], agent: str) -> list[dict]:
    wanted = {
        "agy": ("agy", "agy-bin", "antigravity", "antigravity-cli"),
        "claude": ("claude", "claude-code"),
        "codex": ("codex",),
        "pi": ("pi",),
    }.get(agent, (agent,))
    matched: list[dict] = []
    for proc in procs:
        name, argv0, cmdline = _proc_tokens(proc)
        if name in wanted or argv0 in wanted:
            matched.append(proc)
            continue
        pid = proc.get("pid")
        if pid:
            try:
                exe = os.path.basename(os.readlink(f"/proc/{int(pid)}/exe")).lower()
            except (OSError, ValueError):
                exe = ""
            if any(w in exe for w in wanted):
                matched.append(proc)
                continue
        if any(f"/{w}" in cmdline or cmdline.startswith(w + " ") or cmdline == w for w in wanted):
            matched.append(proc)
    return matched


def _proc_environ(pid: int) -> dict[str, str]:
    try:
        raw = Path(f"/proc/{pid}/environ").read_bytes()
    except OSError:
        return {}
    env: dict[str, str] = {}
    for item in raw.split(b"\x00"):
        if b"=" not in item:
            continue
        key, value = item.split(b"=", 1)
        env[key.decode("utf-8", errors="ignore")] = value.decode("utf-8", errors="ignore")
    return env


def _proc_home(pid: int) -> str:
    env = _proc_environ(pid)
    if env.get("HOME"):
        return env["HOME"]
    try:
        for line in Path(f"/proc/{pid}/status").read_text(encoding="utf-8", errors="ignore").splitlines():
            if line.startswith("Uid:"):
                uid = int(line.split()[1])
                return pwd.getpwuid(uid).pw_dir
    except (OSError, ValueError, KeyError):
        pass
    return str(Path.home())


def _proc_fd_targets(pid: int) -> list[str]:
    targets: list[str] = []
    fd_dir = Path(f"/proc/{pid}/fd")
    try:
        entries = list(fd_dir.iterdir())
    except OSError:
        return targets
    for entry in entries:
        try:
            targets.append(os.readlink(entry))
        except OSError:
            continue
    return targets


def _agy_transcript_from_id(base_dir: Path, conv_id: str) -> str:
    logs_dir = base_dir / "brain" / conv_id / ".system_generated" / "logs"
    for name in ("transcript.jsonl", "transcript_full.jsonl"):
        candidate = logs_dir / name
        if candidate.is_file():
            return str(candidate)
    return ""


def _resolve_agy_session(info: dict, procs: list[dict]) -> str:
    session = info.get("agent_session") or {}
    kind = session.get("kind")
    val = str(session.get("value") or "")
    if kind == "path" and val and os.path.isfile(val):
        return val

    agy_base = Path(os.environ.get("AGY_DATA_DIR") or Path.home() / ".gemini/antigravity-cli")
    if kind == "id" and val:
        found = _agy_transcript_from_id(agy_base, val)
        if found:
            return found

    # 只认当前活跃会话持有的 presence/*.lock；不扫 conversations/*.db，避免启动期扫历史库误匹配
    for proc in _find_agent_procs(procs, "agy") or procs:
        pid = proc.get("pid")
        if not pid:
            continue
        for target in _proc_fd_targets(int(pid)):
            match = re.match(
                r"^(.+/antigravity-cli)/presence/([0-9a-fA-F-]+)\.lock$",
                target,
            )
            if match:
                found = _agy_transcript_from_id(Path(match.group(1)), match.group(2))
                if found:
                    return found
    return ""


def _codex_home(procs: list[dict]) -> Path:
    for proc in _find_agent_procs(procs, "codex"):
        pid = proc.get("pid")
        if pid:
            env = _proc_environ(int(pid))
            if env.get("CODEX_HOME"):
                return Path(env["CODEX_HOME"])
            return Path(_proc_home(int(pid))) / ".codex"
    return Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")


def _iter_codex_session_files(sessions_root: Path, limit: int = 80) -> list[Path]:
    """按日期目录倒序收集最近的 rollout JSONL，避免扫描全部历史。"""
    if not sessions_root.is_dir():
        return []
    found: list[tuple[float, Path]] = []
    try:
        years = sorted((p for p in sessions_root.iterdir() if p.is_dir()), reverse=True)
    except OSError:
        return []
    for year in years:
        try:
            months = sorted((p for p in year.iterdir() if p.is_dir()), reverse=True)
        except OSError:
            continue
        for month in months:
            try:
                days = sorted((p for p in month.iterdir() if p.is_dir()), reverse=True)
            except OSError:
                continue
            for day in days:
                try:
                    for item in day.iterdir():
                        if item.is_file() and item.name.endswith(".jsonl"):
                            try:
                                found.append((item.stat().st_mtime, item))
                            except OSError:
                                pass
                except OSError:
                    continue
                if len(found) >= limit:
                    break
            if len(found) >= limit:
                break
        if len(found) >= limit:
            break
    try:
        for item in sessions_root.iterdir():
            if item.is_file() and item.name.endswith(".jsonl"):
                try:
                    found.append((item.stat().st_mtime, item))
                except OSError:
                    pass
    except OSError:
        pass
    found.sort(key=lambda pair: pair[0], reverse=True)
    return [path for _, path in found[:limit]]


def _codex_session_meta(path: Path) -> dict:
    try:
        with path.open("r", encoding="utf-8", errors="replace") as handle:
            for _ in range(5):
                line = handle.readline()
                if not line:
                    break
                try:
                    entry = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if isinstance(entry, dict) and entry.get("type") == "session_meta":
                    payload = entry.get("payload")
                    return payload if isinstance(payload, dict) else {}
    except OSError:
        pass
    return {}


def _resolve_codex_session(info: dict, procs: list[dict]) -> str:
    session = info.get("agent_session") or {}
    kind = session.get("kind")
    val = str(session.get("value") or "")
    if kind == "path" and val and os.path.isfile(val):
        return val

    sessions_root = _codex_home(procs) / "sessions"
    if kind == "id" and val:
        suffix_exact = f"-{val}.jsonl"
        marker_cont = f"-{val}_"
        matches = [
            p
            for p in _iter_codex_session_files(sessions_root, limit=200)
            if p.name.endswith(suffix_exact) or (marker_cont in p.name and p.name.endswith(".jsonl"))
        ]
        if not matches and sessions_root.is_dir():
            try:
                all_matches = [
                    (p.stat().st_mtime, p)
                    for p in sessions_root.rglob(f"*{val}*.jsonl")
                    if p.is_file() and (p.name.endswith(suffix_exact) or marker_cont in p.name)
                ]
                all_matches.sort(key=lambda pair: pair[0], reverse=True)
                matches = [p for _, p in all_matches]
            except OSError:
                matches = []
        if matches:
            return str(matches[0])

    # 兜底 1：进程打开的 rollout jsonl
    for proc in _find_agent_procs(procs, "codex"):
        pid = proc.get("pid")
        if not pid:
            continue
        for target in _proc_fd_targets(int(pid)):
            if target.endswith(".jsonl") and "/sessions/" in target and os.path.isfile(target):
                return target

    # 兜底 2：按 cwd 匹配最近的主会话（跳过 subagent）
    codex_procs = _find_agent_procs(procs, "codex")
    pane_cwd = (
        (codex_procs[0].get("cwd") if codex_procs else "")
        or info.get("foreground_cwd")
        or info.get("cwd")
        or ""
    )
    if pane_cwd:
        try:
            wanted_cwd = os.path.realpath(pane_cwd)
        except OSError:
            wanted_cwd = pane_cwd
        for path in _iter_codex_session_files(sessions_root, limit=60):
            meta = _codex_session_meta(path)
            if not meta:
                continue
            if meta.get("parent_thread_id") or isinstance(meta.get("source"), dict):
                continue
            meta_cwd = str(meta.get("cwd") or "")
            if not meta_cwd:
                continue
            try:
                norm_meta = os.path.realpath(meta_cwd)
            except OSError:
                norm_meta = meta_cwd
            if norm_meta == wanted_cwd:
                return str(path)
    return ""


def _claude_dir_and_cwd(info: dict, procs: list[dict]) -> tuple[Path, list[int], str]:
    claude_procs = _find_agent_procs(procs, "claude") or procs
    pids = [int(p["pid"]) for p in claude_procs if p.get("pid")]
    proc_cwd = ""
    claude_dir: Path | None = None
    for proc in claude_procs:
        if not proc_cwd and proc.get("cwd"):
            proc_cwd = str(proc["cwd"])
        pid = proc.get("pid")
        if pid and claude_dir is None:
            env = _proc_environ(int(pid))
            if env.get("CLAUDE_CONFIG_DIR"):
                claude_dir = Path(env["CLAUDE_CONFIG_DIR"])
            else:
                claude_dir = Path(_proc_home(int(pid))) / ".claude"
    if claude_dir is None:
        claude_dir = Path(os.environ.get("CLAUDE_CONFIG_DIR") or Path.home() / ".claude")
    cwd = proc_cwd or str(info.get("foreground_cwd") or info.get("cwd") or "")
    return claude_dir, pids, cwd


def _claude_project_slug(cwd: str) -> str:
    return re.sub(r"[^A-Za-z0-9]", "-", cwd)


def _find_claude_jsonl_by_id(projects_dir: Path, session_id: str, preferred_cwd: str = "") -> str:
    if not projects_dir.is_dir() or not session_id:
        return ""
    target_name = f"{session_id}.jsonl"
    if preferred_cwd:
        for raw_cwd in (preferred_cwd, os.path.realpath(preferred_cwd)):
            candidate = projects_dir / _claude_project_slug(raw_cwd) / target_name
            if candidate.is_file():
                return str(candidate)
    try:
        for proj in projects_dir.iterdir():
            if not proj.is_dir():
                continue
            candidate = proj / target_name
            if candidate.is_file():
                return str(candidate)
    except OSError:
        pass
    return ""


def _resolve_claude_session(info: dict, procs: list[dict]) -> str:
    session = info.get("agent_session") or {}
    kind = session.get("kind")
    val = str(session.get("value") or "")
    if kind == "path" and val and os.path.isfile(val):
        return val

    claude_dir, pids, cwd = _claude_dir_and_cwd(info, procs)
    projects_dir = claude_dir / "projects"

    if kind == "id" and val:
        found = _find_claude_jsonl_by_id(projects_dir, val, cwd)
        if found:
            return found

    # 优先用 Claude 运行时写的 sessions/<pid>.json 精确匹配当前 pane
    sessions_dir = claude_dir / "sessions"
    if sessions_dir.is_dir():
        for pid in pids:
            meta_file = sessions_dir / f"{pid}.json"
            if not meta_file.is_file():
                continue
            try:
                data = json.loads(meta_file.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                continue
            sid = str(data.get("sessionId") or data.get("session_id") or "")
            scwd = str(data.get("cwd") or cwd)
            found = _find_claude_jsonl_by_id(projects_dir, sid, scwd)
            if found:
                return found

    # 兜底：按 cwd 对应 projects/<slug>/ 取最新主会话 JSONL（不进入 subagents 子目录）
    if cwd and projects_dir.is_dir():
        tried: set[str] = set()
        for raw_cwd in (cwd, os.path.realpath(cwd)):
            slug = _claude_project_slug(raw_cwd)
            if slug in tried:
                continue
            tried.add(slug)
            proj_dir = projects_dir / slug
            if not proj_dir.is_dir():
                continue
            try:
                files = [p for p in proj_dir.iterdir() if p.is_file() and p.name.endswith(".jsonl")]
                files.sort(key=lambda p: p.stat().st_mtime, reverse=True)
            except OSError:
                files = []
            if files:
                return str(files[0])
    return ""


def _reply_from_pi(path: str) -> tuple[dict | None, str]:
    for entries in _iter_tail_entries(path):
        for entry in reversed(entries):
            if entry.get("type") != "message":
                continue
            message = entry.get("message") or {}
            if message.get("role") != "assistant":
                continue
            content = message.get("content")
            if not isinstance(content, list):
                continue
            text = "\n".join(
                part.get("text", "")
                for part in content
                if isinstance(part, dict) and part.get("type") == "text"
            ).strip()
            if text:
                return {"id": str(entry.get("id", "")), "text": text}, ""
    return None, "还没有 AI 回复"


def _agy_full_content(compact_path: str, step_index: object) -> str:
    full_path = Path(compact_path).with_name("transcript_full.jsonl")
    if not full_path.is_file() or str(full_path) == compact_path:
        return ""
    for entries in _iter_tail_entries(str(full_path), windows=(262144, 1048576, 4194304, 16777216)):
        for entry in reversed(entries):
            if entry.get("type") == "PLANNER_RESPONSE" and entry.get("step_index") == step_index:
                text = str(entry.get("content") or "").strip()
                if text:
                    return text
    return ""


def _reply_from_agy(path: str) -> tuple[dict | None, str]:
    parts = Path(path).parts
    conv_id = ""
    if "brain" in parts:
        idx = parts.index("brain")
        if idx + 1 < len(parts):
            conv_id = parts[idx + 1]
    if not conv_id:
        conv_id = Path(path).stem
    for entries in _iter_tail_entries(path):
        for entry in reversed(entries):
            if entry.get("type") != "PLANNER_RESPONSE":
                continue
            if entry.get("status") not in (None, "DONE"):
                continue
            if entry.get("tool_calls"):
                continue
            text = str(entry.get("content") or "").strip()
            step_index = entry.get("step_index")
            truncated = entry.get("truncated_fields") or []
            if isinstance(truncated, list) and "content" in truncated:
                full_text = _agy_full_content(path, step_index)
                if full_text:
                    text = full_text
            if text:
                rid = f"agy:{conv_id}:{step_index if step_index is not None else entry.get('created_at', '')}"
                return {"id": rid, "text": text}, ""
    return None, "还没有 AI 回复"


def _reply_from_codex(path: str) -> tuple[dict | None, str]:
    base = os.path.basename(path)
    for entries in _iter_tail_entries(path):
        # 优先取 response_item 正式回复，跳过中间过程 commentary
        for entry in reversed(entries):
            if entry.get("type") != "response_item":
                continue
            payload = entry.get("payload") or {}
            if not isinstance(payload, dict):
                continue
            if payload.get("type") != "message" or payload.get("role") != "assistant":
                continue
            if payload.get("phase") == "commentary":
                continue
            if payload.get("status") not in (None, "completed"):
                continue
            content = payload.get("content")
            if not isinstance(content, list):
                continue
            text = "\n".join(
                str(part.get("text") or "")
                for part in content
                if isinstance(part, dict) and part.get("type") in ("output_text", "text")
            ).strip()
            if text:
                rid = str(payload.get("id") or "")
                if not rid:
                    rid = f"codex:{base}:{entry.get('timestamp', '')}"
                return {"id": rid, "text": text}, ""
        # 兜底：部分版本或回合只有 event_msg.task_complete.last_agent_message
        for entry in reversed(entries):
            if entry.get("type") != "event_msg":
                continue
            payload = entry.get("payload") or {}
            if not isinstance(payload, dict) or payload.get("type") != "task_complete":
                continue
            text = str(payload.get("last_agent_message") or "").strip()
            if text:
                rid = str(payload.get("turn_id") or payload.get("root_turn_id") or "")
                if not rid:
                    rid = f"codex:{base}:{entry.get('timestamp', '')}"
                return {"id": rid, "text": text}, ""
    return None, "还没有 AI 回复"


def _reply_from_claude(path: str, *, allow_incomplete: bool = False) -> tuple[dict | None, str]:
    for entries in _iter_tail_entries(path):
        # Claude 一条 assistant 消息可能拆成多行（thinking / text / tool_use），按 message.id 聚合
        groups: dict[str, dict] = {}
        order: list[str] = []
        for idx, entry in enumerate(entries):
            if entry.get("type") != "assistant" or entry.get("isSidechain"):
                continue
            message = entry.get("message") or {}
            if not isinstance(message, dict) or message.get("role") != "assistant":
                continue
            key = str(message.get("id") or entry.get("uuid") or f"line-{idx}")
            group = groups.get(key)
            if group is None:
                group = {"id": key, "texts": [], "has_tool_use": False, "stop_reason": None}
                groups[key] = group
                order.append(key)
            stop_reason = message.get("stop_reason")
            if stop_reason is not None:
                group["stop_reason"] = stop_reason
            content = message.get("content")
            if isinstance(content, str):
                if content.strip():
                    group["texts"].append(content.strip())
            elif isinstance(content, list):
                for part in content:
                    if not isinstance(part, dict):
                        continue
                    ptype = part.get("type")
                    if ptype == "tool_use":
                        group["has_tool_use"] = True
                    elif ptype == "text":
                        piece = str(part.get("text") or "").strip()
                        if piece:
                            group["texts"].append(piece)
        for key in reversed(order):
            group = groups[key]
            if not group["texts"]:
                continue
            if group["has_tool_use"] or group["stop_reason"] == "tool_use":
                continue
            if group["stop_reason"] is None and not allow_incomplete:
                continue
            return {"id": group["id"], "text": "\n".join(group["texts"])}, ""
    return None, "还没有 AI 回复"


def latest_reply(target: str) -> tuple[dict | None, str]:
    """取目标 pane 最新一条 AI 回复。支持 pi / claude / codex / agy。"""
    info = pane_info(target)
    session = info.get("agent_session") or {}
    agent = normalize_agent_name(info.get("agent") or session.get("agent"))
    procs: list[dict] = []
    if not agent:
        procs = pane_process_info(target).get("foreground_processes") or []
        agent = _match_agent_from_procs(procs)
    if agent not in SUPPORTED_REPLY_AGENTS:
        return None, "暂只支持 pi / claude / codex / agy 的回复翻译"

    if agent == "pi":
        if session.get("kind") != "path":
            return None, "找不到 pi 会话文件"
        path = str(session.get("value") or "")
        if not path:
            return None, "找不到 pi 会话文件"
        return _reply_from_pi(path)

    if not procs and session.get("kind") != "path":
        procs = pane_process_info(target).get("foreground_processes") or []

    if agent == "agy":
        path = _resolve_agy_session(info, procs)
        if not path:
            return None, "找不到 agy 会话文件"
        # 优先读紧凑版 transcript.jsonl，避免大工具输出挤掉末尾窗口；正文截断时会自动回查 transcript_full.jsonl
        compact = Path(path).with_name("transcript.jsonl")
        if Path(path).name == "transcript_full.jsonl" and compact.is_file():
            path = str(compact)
        return _reply_from_agy(path)

    if agent == "codex":
        path = _resolve_codex_session(info, procs)
        if not path:
            return None, "找不到 codex 会话文件"
        return _reply_from_codex(path)

    if agent == "claude":
        path = _resolve_claude_session(info, procs)
        if not path:
            return None, "找不到 claude 会话文件"
        allow_incomplete = info.get("agent_status") != "working"
        return _reply_from_claude(path, allow_incomplete=allow_incomplete)

    return None, "暂只支持 pi / claude / codex / agy 的回复翻译"


def _pending_ask_from_jsonl(path: str) -> dict | None:
    """最后一个主会话 tool_use 是 AskUserQuestion 且尚无 tool_result，说明卡片正等着回答。"""
    if not path:
        return None
    entries = tail_jsonl(path, 524288)
    for window in (2097152, 8388608):
        if entries and any(e.get("type") == "assistant" for e in entries):
            break
        entries = tail_jsonl(path, window)

    answered: set[str] = set()
    last_tu: dict | None = None
    for entry in entries:
        if entry.get("isSidechain"):
            continue
        content = (entry.get("message") or {}).get("content")
        if not isinstance(content, list):
            continue
        for part in content:
            if not isinstance(part, dict):
                continue
            if part.get("type") == "tool_result" and part.get("tool_use_id"):
                answered.add(str(part["tool_use_id"]))
            elif entry.get("type") == "assistant" and part.get("type") == "tool_use":
                last_tu = part

    if not last_tu or last_tu.get("name") != "AskUserQuestion":
        return None
    tid = str(last_tu.get("id") or "")
    if not tid or tid in answered:
        return None
    inp = last_tu.get("input")
    if not isinstance(inp, dict) or not isinstance(inp.get("questions"), list) or not inp["questions"]:
        return None
    return {"id": tid, "input": inp}


def _format_ask_input(inp: dict) -> str:
    blocks: list[str] = []
    for idx, q in enumerate(inp.get("questions") or [], 1):
        if not isinstance(q, dict):
            continue
        header = str(q.get("header") or "").strip()
        title = f"Question {idx}" + (f" ({header})" if header else "")
        if q.get("multiSelect"):
            title += " [multi-select]"
        lines = [title + ":", str(q.get("question") or "").strip(), ""]
        for oi, opt in enumerate(q.get("options") or [], 1):
            if isinstance(opt, dict):
                label = str(opt.get("label") or "").strip()
                desc = str(opt.get("description") or "").strip()
            else:
                label, desc = str(opt), ""
            lines.append(f"{oi}. {label}")
            if desc:
                lines.append(f"   {desc}")
        blocks.append("\n".join(lines))
    return "\n\n".join(blocks)


def latest_question_card(target: str) -> tuple[dict | None, str]:
    """只取 Claude AskUserQuestion 问答卡（纯问题与选项文字）。绝不翻译 Bash/命令权限卡，也不读屏幕。"""
    if not target:
        return None, "没有目标 pane"
    info = pane_info(target)
    if not info:
        return None, "目标 pane 已消失"
    session = info.get("agent_session") or {}
    agent = normalize_agent_name(info.get("agent") or session.get("agent"))
    procs: list[dict] = []
    if not agent:
        procs = pane_process_info(target).get("foreground_processes") or []
        agent = _match_agent_from_procs(procs)
    if agent != "claude":
        return None, "问题卡翻译仅支持 Claude 的 AskUserQuestion"
    if not procs:
        procs = pane_process_info(target).get("foreground_processes") or []
    path = _resolve_claude_session(info, procs)
    pend = _pending_ask_from_jsonl(path) if path else None
    if pend:
        text = _format_ask_input(pend["input"])
        if text.strip():
            return {"id": pend["id"], "text": text, "card_kind": "ask"}, ""
    return None, "当前没有等待回答的 AskUserQuestion 问题卡"


class TranslationJob:
    """后台持续读取输出，避免等进程退出时被写满的管道卡住。"""

    def __init__(self, text: str, env: dict) -> None:
        self.completed: subprocess.CompletedProcess | None = None
        self.done = threading.Event()
        self.started = time.time()
        self.finished = 0.0
        self.process = subprocess.Popen(
            [TRANSLATE_BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, env=env, start_new_session=True,
        )
        self.worker = threading.Thread(target=self._collect, args=(text,), daemon=True)
        self.worker.start()

    def _collect(self, text: str) -> None:
        try:
            out, err = self.process.communicate(text.encode("utf-8"))
            self.completed = subprocess.CompletedProcess(self.process.args, self.process.returncode, out, err)
        except OSError as exc:
            self.completed = subprocess.CompletedProcess(self.process.args, 1, b"", str(exc).encode("utf-8"))
        finally:
            self.finished = time.time()
            self.done.set()

    def elapsed(self) -> float:
        return max(0.0, (self.finished or time.time()) - self.started)


def start_reply_translate(text: str) -> TranslationJob:
    env = os.environ.copy()
    for name in ("POLYGLOT_TASK", "POLYGLOT_FOCUS", "POLYGLOT_HISTORY", "POLYGLOT_AGENT_CONTEXT"):
        env.pop(name, None)
    env["POLYGLOT_TARGET_LANGUAGE"] = "ZH"
    return TranslationJob(text, env)


# --- context -------------------------------------------------------------

def history_turns(target: str) -> list[dict]:
    """最近 5 组（中文草稿 -> 英文译文）；assistant 消息只能是英文，不放 AI 中文回译。"""
    return [
        {"draft": str(record.get("draft", "")), "translation": str(record.get("translation", ""))}
        for record in recent_history(target, HISTORY_ROUNDS, user_only=True)
    ]


def agent_context(target: str) -> str:
    """最新一条 AI 英文原文，只作术语和指代参考，不带 rail 的中文回译。"""
    if AGENT_CONTEXT_CHARS <= 0:
        return ""
    for record in reversed(recent_history(target, 50)):
        if record.get("kind") != "ai":
            continue
        text = str(record.get("draft", ""))
        # 长回复的截断提示是中文界面文字，不属于 agent 英文原文。
        text = re.sub(r"\n…（仅翻译原文前 \d+ 字）$", "", text).strip()
        if not is_english_only_reply(text):
            return ""
        if len(text) > AGENT_CONTEXT_CHARS:
            text = "[Earlier part omitted]\n" + text[-AGENT_CONTEXT_CHARS:]
        return text
    return ""


def start_translate(draft: str, target: str) -> TranslationJob:
    env = os.environ.copy()
    for name in ("POLYGLOT_TASK", "POLYGLOT_FOCUS"):
        env.pop(name, None)
    env["POLYGLOT_TARGET_LANGUAGE"] = TARGET_LANGUAGE
    turns = history_turns(target)
    if turns:
        env["POLYGLOT_HISTORY"] = json.dumps(turns, ensure_ascii=False)
    else:
        env.pop("POLYGLOT_HISTORY", None)
    context = agent_context(target)
    if context:
        env["POLYGLOT_AGENT_CONTEXT"] = context
    else:
        env.pop("POLYGLOT_AGENT_CONTEXT", None)
    return TranslationJob(draft, env)


def stop_translate(job: TranslationJob) -> None:
    try:
        os.killpg(job.process.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    if not job.done.wait(1):
        try:
            os.killpg(job.process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        job.done.wait(1)


# --- terminal ------------------------------------------------------------


def debug(*parts) -> None:
    if not DEBUG:
        return
    try:
        with (state_dir() / "debug.log").open("a", encoding="utf-8") as handle:
            handle.write(f"{time.time():.3f} " + " ".join(str(part) for part in parts) + "\n")
        os.chmod(state_dir() / "debug.log", 0o600)
    except OSError:
        pass


def log_request(kind: str, ok: bool, target: str, chars: int, seconds: float = 0.0,
                detail: str = "", attempt: str = "") -> None:
    """每次翻译请求写一行到 translate.log。只记结果、耗时和失败原因，不记原文和译文。"""
    record = {"ts": round(time.time(), 3), "kind": kind, "ok": ok, "target": target,
              "chars": chars, "seconds": round(seconds, 1)}
    if attempt:
        record["attempt"] = attempt
    if detail:
        record["detail"] = detail[:600]
    try:
        path = state_dir() / "translate.log"
        with path.open("a", encoding="utf-8") as handle:
            handle.write(json.dumps(record, ensure_ascii=False) + "\n")
        os.chmod(path, 0o600)
    except OSError:
        pass


BOLD_START = "\x01"
BOLD_END = "\x02"


def char_width(ch: str) -> int:
    if ch in (BOLD_START, BOLD_END):
        return 0
    if unicodedata.combining(ch) or unicodedata.category(ch) in ("Cf", "Mn", "Me"):
        return 0
    if unicodedata.east_asian_width(ch) in ("W", "F"):
        return 2
    return 1


def clip(text: str, width: int, pad: bool = False) -> str:
    used = 0
    result = ""
    for ch in text:
        cw = char_width(ch)
        if used + cw > width:
            break
        result += ch
        used += cw
    return result + (" " * (width - used) if pad else "")


def wrap(text: str, width: int) -> list[str]:
    width = max(1, width)
    lines: list[str] = []
    for para in text.split("\n"):
        if para == "":
            lines.append("")
            continue
        buf = ""
        used = 0
        for ch in para:
            cw = char_width(ch)
            if used + cw > width and buf:
                lines.append(buf)
                buf = ch
                used = cw
            else:
                buf += ch
                used += cw
        lines.append(buf)
    return lines or [""]


def render_flow_divider(kind: str, tick: int, width: int, tag: str = "") -> str:
    """保留分隔线左侧的“上面还有 N 行”，只在它旁边画纯流光箭头，后面接回分隔线。"""
    prefix = ("──" + tag.rstrip() + " ") if tag else "──"
    prefix_clip = clip(prefix, max(0, width - 10))
    rem = max(0, width - sum(char_width(ch) for ch in prefix_clip))

    if kind == "send":
        base, hi = "\033[32m", "\033[1;92m"
        arrow = "<"
        start = (7 - tick) % 8  # 向左流动：亮带从右往左扫
    else:
        base, hi = "\033[34m", "\033[1;94m"
        arrow = ">"
        start = tick % 8  # 向右流动：亮带从左往右扫
    band = {start, (start + 1) % 8, (start + 2) % 8}
    parts = [base]
    for i in range(8):
        parts.append((hi if i in band else base) + arrow)
    arrows = "".join(parts) + "\033[0m"

    tail_w = max(0, rem - 8)
    return "\033[2m" + prefix_clip + "\033[0m" + arrows + "\033[2m" + ("─" * tail_w) + "\033[0m"


class Screen:
    def __init__(self) -> None:
        self.fd = sys.stdin.fileno()
        self.old = termios.tcgetattr(self.fd)
        self.rows, self.cols = 24, 80

    def __enter__(self) -> "Screen":
        tty.setraw(self.fd)
        sys.stdout.write("\033[?1049h\033[?25l\033[?2004h")
        sys.stdout.flush()
        self.measure()
        return self

    def __exit__(self, *_args) -> None:
        sys.stdout.write("\033[?2004l\033[?25h\033[?1049l")
        sys.stdout.flush()
        termios.tcsetattr(self.fd, termios.TCSADRAIN, self.old)

    def measure(self) -> None:
        size = shutil.get_terminal_size(fallback=(80, 24))
        self.cols = max(20, size.columns)
        self.rows = max(6, size.lines)

    def draw(
        self,
        header: str,
        middle: list[str],
        draft_lines: list[str],
        footer: str,
        offset: int,
        status: str = "",
        cursor: tuple[int, int] | None = None,
        banner: tuple[str, int] | None = None,
    ) -> tuple[int, bool]:
        self.measure()
        draft_rows = max(1, min(7, (self.rows - 4 - bool(status)) // 3))
        mid_rows = max(0, self.rows - draft_rows - 4 - bool(status))
        bottom = max(0, len(middle) - mid_rows)
        offset = max(0, min(offset, bottom))
        visible = middle[offset : offset + mid_rows]
        out = ["\033[H\033[2J"]
        out.append(clip(header, self.cols) + "\033[K\r\n")
        out.append("\033[K\r\n")
        for row in visible:
            out.append(row + "\033[K\r\n")
        for _ in range(mid_rows - len(visible)):
            out.append("\033[K\r\n")
        above = offset
        below = bottom - offset
        if above > 0 and below > 0:
            tag = f" ↑{above}行 ↓{below}行 "
        elif above > 0:
            tag = f" ↑上面还有 {above} 行 "
        elif below > 0:
            tag = f" ↓下面还有 {below} 行 "
        else:
            tag = ""
        if banner:
            out.append(render_flow_divider(banner[0], banner[1], self.cols, tag) + "\033[K\r\n")
        else:
            if tag:
                tag_w = sum(char_width(ch) for ch in tag)
                if tag_w + 2 <= self.cols:
                    divider = clip("──" + tag + "─" * (self.cols - 2 - tag_w), self.cols)
                else:
                    divider = "─" * self.cols
            else:
                divider = "─" * self.cols
            out.append("\033[2m" + divider + "\033[0m\r\n")
        draft_top = max(0, len(draft_lines) - draft_rows)
        if cursor is not None:
            draft_top = max(0, min(cursor[0], draft_top))
            if cursor[0] >= draft_top + draft_rows:
                draft_top = cursor[0] - draft_rows + 1
        shown = draft_lines[draft_top : draft_top + draft_rows]
        for row in shown:
            out.append(clip(row, self.cols) + "\033[K\r\n")
        for _ in range(draft_rows - len(shown)):
            out.append("\033[K\r\n")
        if status:
            out.append("\033[2m" + clip(status, self.cols) + "\033[K\033[0m\r\n")
        out.append("\033[7m" + clip(footer, self.cols, pad=True) + "\033[0m")
        if cursor is not None:
            row = 4 + mid_rows + cursor[0] - draft_top
            col = min(self.cols, 3 + cursor[1])
            out.append(f"\033[{row};{col}H\033[?25h")
        sys.stdout.write("".join(out))
        sys.stdout.flush()
        return offset, offset >= bottom


def read_token(fd: int, timeout: float | None = None):
    def read1() -> str:
        data = os.read(fd, 1)
        return data.decode("utf-8", errors="surrogateescape") if data else ""

    def ready(seconds: float) -> bool:
        got, _, _ = select.select([fd], [], [], seconds)
        return bool(got)

    if timeout is not None and not ready(timeout):
        return None

    first = read1()
    if first == "":
        return "ctrl-c"
    if first == "\t":
        return "tab"
    if first == "\x03":
        return "ctrl-c"
    if first == "\x11":
        return "ctrl-q"
    if first == "\x14":
        return "ctrl-t"
    if first == "\x0c":
        return "ctrl-l"
    if first == "\x04":
        return "ctrl-d"
    if first == "\x15":
        return "ctrl-u"
    if first in ("\r", "\n"):
        return "enter"
    if first in ("\x7f", "\x08"):
        return "backspace"
    if first != "\033":
        raw = first.encode("utf-8", errors="surrogateescape")
        while True:
            try:
                return raw.decode("utf-8")
            except UnicodeDecodeError:
                if not ready(0.02):
                    return ""
                nxt = read1()
                if not nxt:
                    return ""
                raw += nxt.encode("utf-8", errors="surrogateescape")

    if not ready(0.05):
        return "esc"
    nxt = read1()
    if nxt in ("\r", "\n"):
        return "alt-enter"
    if nxt != "[":
        return "esc"
    seq = ""
    while ready(0.05):
        ch = read1()
        if not ch:
            break
        seq += ch
        if ch.isalpha() or ch == "~":
            break
        if len(seq) > 16:
            break
    if seq == "A":
        return "up"
    if seq == "B":
        return "down"
    if seq == "C":
        return "right"
    if seq == "D":
        return "left"
    if seq == "3~":
        return "delete"
    if seq == "5~" or (seq.startswith("5;") and seq.endswith("~")):
        return "pgup"
    if seq == "6~" or (seq.startswith("6;") and seq.endswith("~")):
        return "pgdn"
    if seq == "200~":
        pasted = []
        while True:
            ch = read1()
            if ch == "\033" and ready(0.2):
                end = read1()
                if end == "[":
                    rest = ""
                    while True:
                        c2 = read1()
                        rest += c2
                        if c2 == "~" or not c2 or len(rest) > 8:
                            break
                    if rest == "201~":
                        break
                    pasted.append("\033[" + rest)
                    continue
                pasted.append(ch + end)
                continue
            if not ch:
                break
            pasted.append(ch)
        text = "".join(pasted).encode("utf-8", errors="surrogateescape").decode(
            "utf-8", errors="replace"
        )
        return ("paste", text)
    if seq in ("H", "1~", "7~"):
        return "home"
    if seq in ("F", "4~", "8~"):
        return "end"
    return "ignore"


# --- toggle --------------------------------------------------------------


def pick_sibling(me: str, tab: str) -> str:
    candidates = [
        pane
        for pane in list_panes()
        if pane.get("pane_id") != me and (not tab or pane.get("tab_id") == tab)
    ]
    for pane in candidates:
        if pane.get("agent"):
            return str(pane.get("pane_id", ""))
    if candidates:
        return str(candidates[0].get("pane_id", ""))
    return ""


def narrow(pane_id: str) -> None:
    """split 默认对半分；把 rail 收窄到侧栏的宽度。"""
    try:
        result = herdr_json("pane", "layout", "--pane", pane_id).get("result") or {}
    except RuntimeError:
        return
    layout = result.get("layout") or {}
    area_width = int((layout.get("area") or {}).get("width") or 0)
    if area_width <= 0:
        return
    mine = next(
        (pane for pane in layout.get("panes") or [] if pane.get("pane_id") == pane_id),
        None,
    )
    if not mine:
        return
    current = int((mine.get("rect") or {}).get("width") or 0)
    target = max(48, min(MAX_WIDTH, int(area_width * WIDTH_RATIO)))
    if current <= target + 8:
        return
    amount = round((current - target) / area_width, 3)
    herdr_run(
        "pane", "resize", "--pane", pane_id, "--direction", "right", "--amount", str(amount)
    )


def toggle() -> int:
    target = focused_pane()
    info = pane_info(target)
    workspace = info.get("workspace_id", "") or os.environ.get("HERDR_WORKSPACE_ID", "")
    tab = info.get("tab_id", "") or os.environ.get("HERDR_TAB_ID", "")
    key = tab_key(workspace, tab)

    state = load_state(key)
    pane_id = str(state.get("pane_id", ""))
    if pane_info(pane_id):
        # 再按一次就是关：开/关可预期，比"有时聚焦有时关"好记。
        herdr_run("plugin", "pane", "close", pane_id)
        clear_state(key)
        return 0

    clear_state(key)
    if not target:
        print("rail: 找不到当前 pane", file=sys.stderr)
        return 1
    if not tab:
        print("rail: 找不到当前 tab", file=sys.stderr)
        return 1
    data = herdr_json(
        "plugin",
        "pane",
        "open",
        "--plugin",
        PLUGIN_ID,
        "--entrypoint",
        ENTRYPOINT,
        "--placement",
        "split",
        "--direction",
        "right",
        "--target-pane",
        target,
        "--focus",
        "--env",
        f"RAIL_TARGET={target}",
        "--env",
        f"RAIL_TAB_KEY={key}",
    )
    opened = ((data.get("result") or {}).get("plugin_pane") or {}).get("pane") or {}
    new_pane = str(opened.get("pane_id", ""))
    save_state(key, {"pane_id": new_pane, "target": target})
    if new_pane:
        narrow(new_pane)
    return 0


# --- target tracking -----------------------------------------------------


class TargetTracker:
    def __init__(self, me: str, tab: str, key: str, initial: str) -> None:
        self.me = me
        self.tab = tab
        self.key = key
        self._target = initial
        self._lock = threading.Lock()
        self._dirty = threading.Event()
        self._stop = threading.Event()
        self.reply_due = threading.Event()
        self.card_due = threading.Event()

    def target(self) -> str:
        with self._lock:
            return self._target

    def observe(self, pane_id: str) -> None:
        if not pane_id or pane_id == self.me:
            return
        info = pane_info(pane_id)
        if not info:
            return
        if self.tab and info.get("tab_id") != self.tab:
            return
        with self._lock:
            if pane_id == self._target:
                return
            self._target = pane_id
        state = load_state(self.key)
        state["target"] = pane_id
        save_state(self.key, state)
        self._dirty.set()

    def take_dirty(self) -> bool:
        if self._dirty.is_set():
            self._dirty.clear()
            return True
        return False

    def take_reply_due(self) -> bool:
        if self.reply_due.is_set():
            self.reply_due.clear()
            return True
        return False

    def take_card_due(self) -> bool:
        if self.card_due.is_set():
            self.card_due.clear()
            return True
        return False

    def start(self) -> None:
        threading.Thread(target=self._poll, daemon=True).start()
        threading.Thread(target=self._subscribe, daemon=True).start()

    def stop(self) -> None:
        self._stop.set()

    def _poll(self) -> None:
        while not self._stop.is_set():
            try:
                result = herdr_json("pane", "current").get("result") or {}
                self.observe(str((result.get("pane") or {}).get("pane_id", "")))
            except RuntimeError:
                pass
            self._stop.wait(POLL_SECONDS)

    def _subscribe(self) -> None:
        path = os.environ.get("HERDR_SOCKET_PATH") or str(
            Path.home() / ".config/herdr/herdr.sock"
        )
        while not self._stop.is_set():
            subscribed = self.target()
            subscriptions: list[dict] = [{"type": "pane.focused"}]
            if subscribed:
                subscriptions.append(
                    {"type": "pane.agent_status_changed", "pane_id": subscribed}
                )
            try:
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.connect(path)
            except OSError:
                self._stop.wait(10)
                continue
            reconnect_wait = 10.0
            try:
                request = {
                    "id": "rail-focus",
                    "method": "events.subscribe",
                    "params": {"subscriptions": subscriptions},
                }
                sock.sendall((json.dumps(request) + "\n").encode())
                sock.settimeout(5)
                buffer = b""
                while not self._stop.is_set():
                    try:
                        chunk = sock.recv(65536)
                    except socket.timeout:
                        if self.target() != subscribed:
                            reconnect_wait = 0.2
                            break
                        continue
                    except OSError:
                        break
                    if not chunk:
                        # 服务端重启或关闭 socket（EOF）：断开并重连，避免在已关闭连接上空转。
                        reconnect_wait = 2.0
                        break
                    buffer += chunk
                    need_reconnect = False
                    while b"\n" in buffer:
                        line, buffer = buffer.split(b"\n", 1)
                        if not line.strip():
                            continue
                        try:
                            message = json.loads(line)
                        except json.JSONDecodeError:
                            continue
                        if message.get("error"):
                            # 目标 pane 可能已消失：去掉状态订阅重试，焦点订阅保留。
                            reconnect_wait = 2.0
                            buffer = b""
                            need_reconnect = True
                            break
                        payload = message.get("data")
                        if not isinstance(payload, dict):
                            continue
                        name = message.get("event") or payload.get("type")
                        if not isinstance(name, str) or not name:
                            continue
                        pane_id = payload.get("pane_id")
                        if not isinstance(pane_id, str):
                            pane_id = (payload.get("pane") or {}).get("pane_id", "")
                        if not pane_id:
                            continue
                        if name in ("pane_agent_status_changed", "pane.agent_status_changed"):
                            with self._lock:
                                mine = pane_id == self._target
                            debug("status-event", pane_id, payload.get("agent_status"), "mine", mine)
                            if mine and payload.get("agent_status") in ("idle", "done"):
                                self.reply_due.set()
                            if mine and payload.get("agent_status") == "blocked":
                                self.card_due.set()
                            continue
                        if name in ("pane_focused", "pane.focused"):
                            self.observe(pane_id)
                    if need_reconnect:
                        break
                    if self.target() != subscribed:
                        # 目标换了，状态订阅要跟着换 pane_id。
                        reconnect_wait = 0.2
                        break
            finally:
                try:
                    sock.close()
                except OSError:
                    pass
            self._stop.wait(reconnect_wait)


# --- view ----------------------------------------------------------------


CONTROL_TOKENS = {
    "tab",
    "home",
    "end",
    "ignore",
    "esc",
    "ctrl-c",
    "ctrl-d",
    "ctrl-q",
    "ctrl-t",
    "ctrl-u",
    "ctrl-l",
    "backspace",
    "delete",
    "left",
    "right",
    "enter",
    "up",
    "down",
    "pgup",
    "pgdn",
    "alt-enter",
}


def draft_lines(draft: str, width: int) -> list[str]:
    if not draft:
        return ["│ （在这里写中文，alt+enter 译成英文并填进目标 pane）"]
    body = wrap(draft, max(8, width - 2))
    return ["│ " + line for line in body]


def draft_layout(draft: str, cursor: int, width: int) -> tuple[list[str], tuple[int, int], list[tuple[int, int]]]:
    """同一份列坐标用于换行、光标绘制和上下移动。"""
    limit = max(1, width - 2)
    lines = [""]
    positions = [(0, 0)]
    row = col = 0
    for ch in draft:
        if ch == "\n":
            lines.append("")
            row += 1
            col = 0
        else:
            cw = char_width(ch)
            if col + cw > limit:
                lines.append("")
                row += 1
                col = 0
                positions[-1] = (row, col)
            lines[row] += ch
            col += cw
            if col == limit:
                lines.append("")
                row += 1
                col = 0
        positions.append((row, col))
    shown = ["│ " + line for line in lines] if draft else draft_lines("", width)
    return shown, positions[max(0, min(cursor, len(draft)))], positions


def move_cursor(draft: str, cursor: int, token: str, width: int) -> int:
    if token == "left":
        return max(0, cursor - 1)
    if token == "right":
        return min(len(draft), cursor + 1)
    if token == "home":
        return draft.rfind("\n", 0, cursor) + 1
    if token == "end":
        end = draft.find("\n", cursor)
        return end if end >= 0 else len(draft)
    _, (row, col), positions = draft_layout(draft, cursor, width)
    wanted = row + (-1 if token == "up" else 1)
    candidates = [(abs(c - col), i) for i, (r, c) in enumerate(positions) if r == wanted]
    return min(candidates)[1] if candidates else cursor


def _cached_process_agent(target: str) -> str:
    now = time.time()
    cached = _PROC_AGENT_CACHE.get(target)
    if cached and now - cached[0] < POLL_SECONDS:
        return cached[1]
    procs = pane_process_info(target).get("foreground_processes") or []
    agent = _match_agent_from_procs(procs)
    _PROC_AGENT_CACHE[target] = (now, agent)
    return agent


def describe_target(target: str) -> tuple[str, str, bool]:
    if not target:
        return "（没有目标，去聚焦一个 pane）", "", False
    info = pane_info(target)
    if not info:
        return f"{target}（已消失，去聚焦一个 pane）", "", False
    session = info.get("agent_session") or {}
    raw_agent = normalize_agent_name(info.get("agent") or session.get("agent"))
    if not raw_agent:
        raw_agent = _cached_process_agent(target)
    agent = raw_agent or "pane"
    cwd = info.get("foreground_cwd") or info.get("cwd") or ""
    if raw_agent == "pi":
        supports = session.get("kind") == "path"
    else:
        supports = raw_agent in SUPPORTED_REPLY_AGENTS
    return f"{agent} {target}", cwd, supports


USER_COLOR = os.environ.get("RAIL_USER_COLOR", "36")  # 36=青 34=蓝 35=紫 33=黄 0=默认


def _markdown_inline(text: str) -> str:
    """用零宽内部标记记录粗体范围，行内代码保持原样。"""
    def mark_bold(segment: str) -> str:
        return re.sub(
            r"(?<!\\)\*\*(?=\S)(.+?)(?<=\S)(?<!\\)\*\*",
            lambda match: BOLD_START + match.group(1) + BOLD_END,
            segment,
        )

    parts: list[str] = []
    plain_start = 0
    index = 0
    while index < len(text):
        if text[index] != "`":
            index += 1
            continue
        parts.append(mark_bold(text[plain_start:index]))
        run_end = index + 1
        while run_end < len(text) and text[run_end] == "`":
            run_end += 1
        delimiter = text[index:run_end]
        close = text.find(delimiter, run_end)
        if close < 0:
            parts.append(text[index:])
            return "".join(parts)
        parts.append(text[index:close + len(delimiter)])
        index = close + len(delimiter)
        plain_start = index
    parts.append(mark_bold(text[plain_start:]))
    return "".join(parts)


def _markdown_heading(line: str) -> str | None:
    match = re.match(r"^(\s{0,3})#{1,6}(?:[ \t]+(.*)|[ \t]*$)", line)
    if not match:
        return None
    content = re.sub(r"[ \t]+#+[ \t]*$", "", match.group(2) or "")
    return match.group(1) + BOLD_START + _markdown_inline(content) + BOLD_END


def _ansi_bold_lines(lines: list[str]) -> list[str]:
    """粗体跨自动换行时，每行独立关闭再重开，避免样式泄漏到其他区域。"""
    result: list[str] = []
    depth = 0
    for line in lines:
        output: list[str] = ["\033[1m"] if depth else []
        for ch in line:
            if ch == BOLD_START:
                if depth == 0:
                    output.append("\033[1m")
                depth += 1
            elif ch == BOLD_END:
                if depth:
                    depth -= 1
                    if depth == 0:
                        output.append("\033[22m")
            else:
                output.append(ch)
        if depth:
            output.append("\033[22m")
        result.append("".join(output))
    return result


def _display_width(text: str) -> int:
    return sum(char_width(ch) for ch in text)


def _split_table_row(line: str) -> list[str] | None:
    """拆分 Markdown pipe 行；转义和行内代码里的竖线不是列边界。"""
    if "|" not in line:
        return None
    cells: list[str] = []
    cell: list[str] = []
    raw = line.strip()
    in_code = False
    splits = 0
    index = 0
    while index < len(raw):
        ch = raw[index]
        if ch == "\\" and index + 1 < len(raw) and raw[index + 1] == "|":
            cell.append("|")
            index += 2
            continue
        if ch == "`":
            in_code = not in_code
            cell.append(ch)
        elif ch == "|" and not in_code:
            cells.append("".join(cell).strip())
            cell = []
            splits += 1
        else:
            cell.append(ch)
        index += 1
    if not splits:
        return None
    cells.append("".join(cell).strip())
    if cells and cells[0] == "":
        cells.pop(0)
    if cells and cells[-1] == "":
        cells.pop()
    return cells


def _pad_table_cell(text: str, width: int, align: str) -> str:
    text = clip(text, width)
    padding = max(0, width - _display_width(text))
    if align == "right":
        return " " * padding + text
    if align == "center":
        left = padding // 2
        return " " * left + text + " " * (padding - left)
    return text + " " * padding


def _markdown_table_lines(
    header: list[str], separators: list[str], rows: list[list[str]], width: int
) -> list[str] | None:
    columns = max([len(header), len(separators)] + [len(row) for row in rows])
    available = width - 3 * columns - 1
    if not columns or available < 2 * columns:
        return None
    normalized = [
        [_markdown_inline(cell) for cell in row + [""] * (columns - len(row))]
        for row in [header] + rows
    ]
    alignments = []
    for separator in separators:
        alignments.append(
            "center" if separator.startswith(":") and separator.endswith(":")
            else "right" if separator.endswith(":") else "left"
        )
    alignments.extend(["left"] * (columns - len(alignments)))
    widths = [
        min(available, max([2] + [_display_width(row[index]) for row in normalized]))
        for index in range(columns)
    ]
    while sum(widths) > available:
        index = max(range(columns), key=lambda item: widths[item])
        widths[index] -= 1

    def border(left: str, middle: str, right: str) -> str:
        return left + middle.join("─" * (column + 2) for column in widths) + right

    def row_lines(row: list[str]) -> list[str]:
        wrapped = [wrap(row[index], widths[index]) for index in range(columns)]
        result = []
        for line_index in range(max(len(cell) for cell in wrapped)):
            cells = [
                _pad_table_cell(
                    cell[line_index] if line_index < len(cell) else "",
                    widths[index], alignments[index],
                )
                for index, cell in enumerate(wrapped)
            ]
            result.append("│ " + " │ ".join(cells) + " │")
        return result

    lines = [border("┌", "┬", "┐")]
    lines.extend(row_lines(normalized[0]))
    lines.append(border("├", "┼", "┤"))
    for index, row in enumerate(normalized[1:]):
        if index:
            lines.append(border("├", "┼", "┤"))
        lines.extend(row_lines(row))
    lines.append(border("└", "┴", "┘"))
    return lines


def _markdown_lines(text: str, width: int) -> list[str]:
    """只把真正的 Markdown 表格变成终端表格，其余内容维持原来的换行规则。"""
    source = text.split("\n")
    lines: list[str] = []
    index = 0
    fence = ""
    while index < len(source):
        line = source[index]
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if marker:
            lines.extend(wrap(line, width))
            char = marker.group(1)[0]
            if not fence:
                fence = char
            elif fence == char:
                fence = ""
            index += 1
            continue
        if fence:
            lines.extend(wrap(line, width))
            index += 1
            continue
        header = _split_table_row(line)
        separators = _split_table_row(source[index + 1]) if index + 1 < len(source) else None
        if (
            header and separators and len(header) == len(separators)
            and all(re.fullmatch(r":?-{3,}:?", cell) for cell in separators)
        ):
            rows: list[list[str]] = []
            end = index + 2
            while end < len(source):
                row = _split_table_row(source[end])
                if row is None:
                    break
                rows.append(row)
                end += 1
            table = _markdown_table_lines(header, separators, rows, width)
            if table is not None:
                lines.extend(table)
                index = end
                continue
        heading = _markdown_heading(line)
        lines.extend(wrap(heading if heading is not None else _markdown_inline(line), width))
        index += 1
    return lines or [""]


def turn_lines(label: str, text: str, width: int, color: str = "") -> list[str]:
    body = _markdown_lines(text, max(8, width - 5))
    lines = _ansi_bold_lines([label + body[0]] + ["     " + line for line in body[1:]])
    if color and color != "0":
        lines = [f"\033[{color}m" + line + "\033[0m" for line in lines]
    return lines


def middle_lines(
    stage: str,
    records: list[dict],
    translation: str,
    width: int,
    spinner: str,
) -> list[str]:
    lines: list[str] = []
    for record in records:
        if record.get("kind") == "ai":
            lines.extend(turn_lines("AI › ", str(record.get("draft", "")), width))
        elif record.get("kind") == "card":
            lines.extend(turn_lines("问 › ", str(record.get("draft", "")), width, color="33"))
        else:
            lines.extend(turn_lines("你 › ", str(record.get("draft", "")), width, color=USER_COLOR))
        lines.extend(turn_lines("译 › ", str(record.get("translation", "")), width))
        lines.append("")
    if translation:
        lines.extend(turn_lines("译 › ", translation + "（未填入）", width))
        lines.append("")
    if stage == "running":
        lines.append(f"翻译中 {spinner}（esc 取消）")
        lines.append("")
    if not lines:
        lines.append("（这里会像聊天一样留下每一轮：你写的中文 + 译出的英文）")
        lines.append("")
        lines.append("先在下面的草稿里写中文，然后 alt+enter。")
        lines.append("译文会追加到目标 pane 的输入框，不会回车发送。")
    return lines


def close_if_mine(key: str, me: str) -> None:
    state = load_state(key)
    if str(state.get("pane_id", "")) == me:
        clear_state(key)


def view() -> int:
    me = os.environ.get("HERDR_PANE_ID", "")
    info = pane_info(me)
    tab = info.get("tab_id", "") or os.environ.get("HERDR_TAB_ID", "")
    workspace = info.get("workspace_id", "") or os.environ.get("HERDR_WORKSPACE_ID", "")
    key = os.environ.get("RAIL_TAB_KEY") or tab_key(workspace, tab)

    state = load_state(key)
    initial = os.environ.get("RAIL_TARGET") or str(state.get("target", ""))
    if not initial or initial == me or not pane_info(initial):
        initial = pick_sibling(me, tab)
        if initial:
            state["target"] = initial
            state["pane_id"] = state.get("pane_id") or me
            save_state(key, state)

    tracker = TargetTracker(me, tab, key, initial)
    tracker.start()

    draft_target = initial
    draft, cursor, translation = load_draft(initial)
    notice = ""
    stage = "idle"
    offset = 0
    follow = True
    records = recent_history(initial, SHOW_ROUNDS)
    proc: TranslationJob | None = None
    request_meta: tuple[str, str] | None = None
    auto_proc: TranslationJob | None = None
    auto_meta: tuple[str, str, str] | None = None
    auto_deadline = 0.0
    auto_retry_at = 0.0
    auto_attempt = 0
    auto_max_attempts = 1
    reply_check_at = 0.0
    next_reply_check = time.time() + REPLY_POLL_SECONDS
    card_proc: TranslationJob | None = None
    card_meta: tuple[str, str, str] | None = None
    card_deadline = 0.0
    card_retry_at = 0.0
    card_attempt = 0
    card_max_attempts = 1
    card_check_at = time.time() + 0.2 if AUTO_CARD else 0.0
    next_card_check = time.time() + 1.0
    seen_card_ids: dict[str, list[str]] = {}
    spinner = "·"
    deadline = 0.0
    last_frame = None
    seen_reply_ids: dict[str, str] = {}

    def seed_reply_baseline(pane_id: str) -> None:
        """首次附着到某个目标 pane 时记下已有最新回复 ID，不自动翻译打开前的历史回复。"""
        if not pane_id or pane_id in seen_reply_ids:
            return
        reply, _ = latest_reply(pane_id)
        seen_reply_ids[pane_id] = str(reply.get("id", "")) if reply else ""

    if AUTO_REPLY and initial:
        seed_reply_baseline(initial)

    def fail_reply(summary: str, detail: str = "", seconds: float = 0.0) -> None:
        nonlocal auto_meta, auto_retry_at, notice, last_frame
        assert auto_meta is not None
        target_now, _, source = auto_meta
        log_request("ai", False, target_now, len(source), seconds, f"{summary}：{detail}" if detail else summary,
                    f"{auto_attempt}/{auto_max_attempts}")
        if auto_attempt < auto_max_attempts:
            auto_retry_at = time.time() + 1.0
            summary += f"，准备重试 {auto_attempt}/{auto_max_attempts - 1}"
        else:
            destination, reply_id, _ = auto_meta
            seen_reply_ids[destination] = reply_id
            auto_meta = None
            if auto_attempt > 1:
                summary += f"，已重试 {auto_attempt - 1} 次"
            summary += "，按 Ctrl+T 重试"
        # 提示留在前面，原因截短，免得长报错把重试提示挤出状态行。
        notice = (f"{summary}：{detail[:200]}" if detail else summary)[:300]
        last_frame = None

    def start_reply_attempt() -> None:
        nonlocal auto_proc, auto_attempt, auto_deadline, auto_retry_at, last_frame
        assert auto_meta is not None
        auto_attempt += 1
        auto_retry_at = 0.0
        try:
            auto_proc = start_reply_translate(auto_meta[2])
        except OSError as exc:
            fail_reply("AI 回复翻译命令起不来", str(exc))
            return
        auto_deadline = time.time() + TRANSLATE_TIMEOUT
        last_frame = None

    def begin_reply(force: bool = False) -> None:
        nonlocal auto_meta, auto_attempt, auto_max_attempts, notice, last_frame
        if not force and not AUTO_REPLY:
            return
        debug("begin_reply", "force", force)
        if auto_meta is not None:
            if force:
                notice = "AI 回复正在翻译…"
                last_frame = None
            return
        target_now = tracker.target()
        reply, why = latest_reply(target_now)
        if reply is None:
            if force:
                notice = why
                last_frame = None
            return
        rid = str(reply.get("id", ""))
        if not force and (
            rid == last_ai_reply_id(target_now)
            or (rid and rid == seen_reply_ids.get(target_now))
        ):
            return
        text = reply["text"]
        if not force and not is_english_only_reply(text):
            if rid:
                seen_reply_ids[target_now] = rid
            debug("skip-non-english", target_now, rid)
            return
        auto_meta = (target_now, rid, text)
        auto_attempt = 0
        auto_max_attempts = 1 + REPLY_MAX_RETRIES
        start_reply_attempt()

    def mark_card_seen(pane_id: str, cid: str) -> None:
        if not pane_id or not cid:
            return
        ids = seen_card_ids.setdefault(pane_id, [])
        if cid not in ids:
            ids.append(cid)
            if len(ids) > 100:
                del ids[:-100]

    def fail_card(summary: str, detail: str = "", seconds: float = 0.0) -> None:
        nonlocal card_meta, card_retry_at, notice, last_frame
        assert card_meta is not None
        t_now, _, source = card_meta
        log_request("card", False, t_now, len(source), seconds, f"{summary}：{detail}" if detail else summary,
                    f"{card_attempt}/{card_max_attempts}")
        if card_attempt < card_max_attempts:
            card_retry_at = time.time() + 1.0
            summary += f"，准备重试 {card_attempt}/{card_max_attempts - 1}"
        else:
            mark_card_seen(t_now, card_meta[1])
            card_meta = None
            if card_attempt > 1:
                summary += f"，已重试 {card_attempt - 1} 次"
            summary += "，按 Ctrl+T 重试"
        notice = (f"{summary}：{detail[:160]}" if detail else summary)[:300]
        last_frame = None

    def start_card_attempt() -> None:
        nonlocal card_proc, card_attempt, card_deadline, card_retry_at, last_frame
        assert card_meta is not None
        card_attempt += 1
        card_retry_at = 0.0
        try:
            card_proc = start_reply_translate(card_meta[2])
        except OSError as exc:
            fail_card("问题卡翻译命令起不来", str(exc))
            return
        card_deadline = time.time() + TRANSLATE_TIMEOUT
        last_frame = None

    def begin_card(force: bool = False) -> bool:
        nonlocal card_meta, card_attempt, card_max_attempts, notice, last_frame
        if not force and not AUTO_CARD:
            return False
        if card_meta is not None or card_proc is not None:
            if force:
                notice = "问题卡正在翻译…"
                last_frame = None
            return True
        target_now = tracker.target()
        if not target_now:
            return False
        card, why = latest_question_card(target_now)
        if card is None:
            if force:
                debug("no-card", target_now, why)
            return False
        cid = str(card["id"])
        if not force and (cid in seen_card_ids.get(target_now, []) or cid == last_card_id(target_now)):
            return False
        card_meta = (target_now, cid, card["text"])
        card_attempt = 0
        card_max_attempts = 1 + REPLY_MAX_RETRIES
        start_card_attempt()
        return True

    def fill_translation(destination: str, source: str, text: str) -> None:
        nonlocal draft, cursor, translation, notice, records, follow, last_frame
        trouble = send_text(destination, text)
        if trouble:
            save_draft(destination, source, len(source), text)
            log_request("fill", False, destination, len(text), detail=trouble)
            if destination == draft_target:
                translation = text
            retry_hint = "Alt+Enter 重试填入" if destination == draft_target else f"切回 {destination} 后重试填入"
            notice = f"{destination} 填入失败：{trouble}（译文已保留，{retry_hint}）"
        else:
            append_history(destination, source, text)
            save_draft(destination, "", 0)
            if destination == draft_target:
                draft, cursor, translation = "", 0, ""
            records = recent_history(draft_target, SHOW_ROUNDS)
            notice = f"已填入 {destination}（{len(text)} 字，未发送）"
            follow = True
        last_frame = None

    try:
        with Screen() as screen:
            while True:
                target = tracker.target()
                if tracker.take_dirty() or target != draft_target:
                    target = tracker.target()
                    save_draft(draft_target, draft, cursor, translation)
                    draft_target = target
                    draft, cursor, translation = load_draft(target)
                    records = recent_history(target, SHOW_ROUNDS)
                    notice = ""
                    follow = True
                    if AUTO_REPLY:
                        if target and target not in seen_reply_ids:
                            seed_reply_baseline(target)
                            reply_check_at = 0.0
                        else:
                            reply_check_at = time.time()
                    else:
                        reply_check_at = 0.0
                    card_check_at = time.time() if AUTO_CARD else 0.0
                    last_frame = None

                take_card_due = getattr(tracker, "take_card_due", None)
                if take_card_due and take_card_due() and AUTO_CARD:
                    card_check_at = time.time()
                if AUTO_CARD and time.time() >= next_card_check:
                    next_card_check = time.time() + REPLY_POLL_SECONDS
                    if not card_check_at and card_meta is None and card_proc is None:
                        card_check_at = time.time()
                if card_retry_at and time.time() >= card_retry_at:
                    start_card_attempt()
                if card_check_at and time.time() >= card_check_at and card_meta is None and card_proc is None:
                    card_check_at = 0.0
                    begin_card()

                if tracker.take_reply_due() and AUTO_REPLY:
                    reply_check_at = time.time()
                if AUTO_REPLY and time.time() >= next_reply_check:
                    next_reply_check = time.time() + REPLY_POLL_SECONDS
                    if not reply_check_at:
                        reply_check_at = time.time()
                if auto_retry_at and time.time() >= auto_retry_at:
                    start_reply_attempt()
                if reply_check_at and time.time() >= reply_check_at:
                    if auto_meta is None:
                        reply_check_at = 0.0
                        begin_reply()
                    else:
                        reply_check_at = time.time() + 1.0

                if auto_proc is not None and auto_proc.completed is not None:
                    result = auto_proc.completed
                    out, err, code = result.stdout, result.stderr, result.returncode
                    text = out.decode("utf-8", errors="replace").strip()
                    trouble = err.decode("utf-8", errors="replace").strip()
                    elapsed = auto_proc.elapsed()
                    auto_proc = None
                    if code == 0 and text:
                        assert auto_meta is not None
                        t, rid, source = auto_meta
                        auto_meta = None
                        log_request("ai", True, t, len(source), elapsed)
                        seen_reply_ids[t] = rid
                        append_history(t, source, text, kind="ai", reply_id=rid)
                        records = recent_history(draft_target, SHOW_ROUNDS)
                        notice = f"{t} AI 回复已译（{len(text)} 字）"
                        if t == draft_target:
                            follow = True
                    else:
                        detail = trouble or (f"退出码 {code}" if code else "译文为空")
                        fail_reply("AI 回复翻译失败", detail, elapsed)
                    last_frame = None
                if auto_proc is not None and time.time() > auto_deadline:
                    elapsed = auto_proc.elapsed()
                    stop_translate(auto_proc)
                    auto_proc = None
                    fail_reply("AI 回复翻译超时", seconds=elapsed)

                if proc is not None and proc.completed is not None:
                    job, proc = proc, None
                    result = job.completed
                    out, err, code = result.stdout, result.stderr, result.returncode
                    text = out.decode("utf-8", errors="replace").strip()
                    trouble = err.decode("utf-8", errors="replace").strip()
                    stage = "idle"
                    completed_meta, request_meta = request_meta, None
                    if completed_meta:
                        ok = code == 0 and bool(text)
                        log_request("draft", ok, completed_meta[0], len(completed_meta[1]), job.elapsed(),
                                    "" if ok else (trouble or f"退出码 {code}"))
                    if code != 0 or not text:
                        notice = (trouble or f"翻译失败（退出码 {code}）")[:600]
                    elif completed_meta:
                        destination, source = completed_meta
                        debug("fill", destination, "chars", len(text))
                        fill_translation(destination, source, text)
                    last_frame = None

                if proc is not None and deadline and time.time() > deadline:
                    if request_meta:
                        log_request("draft", False, request_meta[0], len(request_meta[1]), proc.elapsed(),
                                    f"rail 超过 {TRANSLATE_TIMEOUT:.0f}s，已放弃")
                    stop_translate(proc)
                    proc = None
                    request_meta = None
                    stage = "idle"
                    notice = f"翻译超过 {TRANSLATE_TIMEOUT:.0f}s，已放弃；草稿已保留"
                    last_frame = None

                if card_proc is not None and card_proc.completed is not None:
                    result = card_proc.completed
                    out, err, code = result.stdout, result.stderr, result.returncode
                    text = out.decode("utf-8", errors="replace").strip()
                    trouble = err.decode("utf-8", errors="replace").strip()
                    elapsed = card_proc.elapsed()
                    card_proc = None
                    if code == 0 and text:
                        assert card_meta is not None
                        t, cid, source = card_meta
                        card_meta = None
                        log_request("card", True, t, len(source), elapsed)
                        mark_card_seen(t, cid)
                        append_history(t, source, text, kind="card", reply_id=cid)
                        records = recent_history(draft_target, SHOW_ROUNDS)
                        notice = f"{t} 问题卡已译（{len(text)} 字）"
                        if t == draft_target:
                            follow = True
                        if AUTO_CARD:
                            card_check_at = time.time() + 0.3
                    else:
                        detail = trouble or (f"退出码 {code}" if code else "译文为空")
                        fail_card("问题卡翻译失败", detail, elapsed)
                    last_frame = None
                if card_proc is not None and time.time() > card_deadline:
                    elapsed = card_proc.elapsed()
                    stop_translate(card_proc)
                    card_proc = None
                    fail_card("问题卡翻译超时", seconds=elapsed)

                if stage == "running":
                    spinner = "·" if spinner == "·" else "⋯"
                agent_label, cwd, supports_reply = describe_target(target)
                header = f"rail  →  {agent_label}"
                if cwd:
                    header += f"   {cwd}"
                if auto_meta is not None:
                    header += "   · 译AI中"
                if card_meta is not None:
                    header += "   · 译问题卡中"
                screen.measure()
                middle = middle_lines(stage, records, translation, screen.cols, spinner)
                # 按宽度逐级缩短：Ctrl+L 始终可见，最窄时只去掉 Ctrl+U。
                footer = f"Alt+Enter 填入 · Ctrl+U 清草稿 · Ctrl+L 清屏 · ↑↓ 滚动 · Ctrl+Q 关 · {len(draft)} 字"
                if sum(char_width(ch) for ch in footer) > screen.cols:
                    footer = f"Alt+Enter 填入 · Ctrl+U 清草稿 · Ctrl+L 清屏 · Ctrl+Q 关"
                if sum(char_width(ch) for ch in footer) > screen.cols:
                    footer = f"Alt+Enter 填入 · Ctrl+U 清草稿 · Ctrl+L 清屏"
                if sum(char_width(ch) for ch in footer) > screen.cols:
                    footer = f"Alt+Enter 填入 · Ctrl+L 清屏 · Ctrl+Q 关"
                if stage == "running":
                    footer = f"译往 {request_meta[0] if request_meta else target} · ↑↓ 滚动 · Esc 取消 · Ctrl+Q 关"
                    if sum(char_width(ch) for ch in footer) > screen.cols:
                        footer = f"译往 {request_meta[0] if request_meta else target} · Esc 取消 · Ctrl+Q 关"
                draft_view, cursor_position, _ = draft_layout(draft, cursor, screen.cols)
                capability = (("AI 回复：自动翻译 · Ctrl+T 重译") if AUTO_REPLY else "AI 回复：Ctrl+T 手动翻译") if supports_reply else "AI 回复翻译支持 Pi / Claude / Codex / Agy；中文草稿可正常填入"

                banner: tuple[str, int] | None = None
                if stage == "running":
                    banner = ("send", int(time.time() * 4))
                elif auto_meta is not None or card_meta is not None:
                    banner = ("back", int(time.time() * 4))
                frame = (header, tuple(middle), tuple(draft_view), footer, notice, cursor_position, offset, follow, screen.rows, screen.cols, banner)
                if frame != last_frame:
                    offset, at_bottom = screen.draw(
                        header,
                        middle,
                        draft_view,
                        footer,
                        10**9 if follow else offset,
                        status=notice or capability,
                        cursor=cursor_position,
                        banner=banner,
                    )
                    follow = at_bottom
                    last_frame = (header, tuple(middle), tuple(draft_view), footer, notice, cursor_position, offset, follow, screen.rows, screen.cols, banner)

                token = read_token(screen.fd, 0.3)
                if token is None:
                    continue
                debug("token", repr(token), "stage", stage, "draft", len(draft))

                if token in ("ctrl-q", "ctrl-c"):
                    break
                if token == "pgup":
                    follow = False
                    offset = max(0, offset - 10)
                    last_frame = None
                    continue
                if token == "pgdn":
                    offset += 10
                    last_frame = None
                    continue
                if token == "ctrl-l":
                    clear_history(draft_target)
                    records = []
                    translation = ""
                    offset = 0
                    follow = True
                    notice = "已清空翻译区（仅当前目标）"
                    save_draft(draft_target, draft, cursor)
                    last_frame = None
                    continue
                if stage == "running":
                    if token == "up":
                        follow = False
                        offset = max(0, offset - SCROLL_LINES)
                        last_frame = None
                    elif token == "down":
                        offset += SCROLL_LINES
                        last_frame = None
                    elif token == "esc":
                        if proc is not None:
                            stop_translate(proc)
                            proc = None
                        stage = "idle"
                        request_meta = None
                        notice = "已取消"
                        last_frame = None
                    continue

                if token == "backspace":
                    if cursor:
                        draft = draft[: cursor - 1] + draft[cursor:]
                        cursor -= 1
                        translation = ""
                        save_draft(draft_target, draft, cursor)
                    last_frame = None
                    continue
                if token == "delete":
                    draft = draft[:cursor] + draft[cursor + 1 :]
                    translation = ""
                    save_draft(draft_target, draft, cursor)
                    last_frame = None
                    continue
                if token in ("up", "down") and len(draft_view) <= 1:
                    if token == "up":
                        follow = False
                        offset = max(0, offset - SCROLL_LINES)
                    else:
                        offset += SCROLL_LINES
                    last_frame = None
                    continue
                if token in ("left", "right", "up", "down", "home", "end"):
                    cursor = move_cursor(draft, cursor, token, screen.cols)
                    save_draft(draft_target, draft, cursor, translation)
                    last_frame = None
                    continue
                if token == "ctrl-u":
                    draft = ""
                    cursor = 0
                    translation = ""
                    notice = ""
                    follow = True
                    save_draft(draft_target, draft, cursor)
                    last_frame = None
                    continue
                if token == "enter":
                    draft = draft[:cursor] + "\n" + draft[cursor:]
                    cursor += 1
                    translation = ""
                    save_draft(draft_target, draft, cursor)
                    last_frame = None
                    continue
                if token == "ctrl-t":
                    if not begin_card(force=True):
                        begin_reply(force=True)
                    continue
                if token in ("alt-enter", "ctrl-d"):
                    if not draft.strip():
                        notice = "草稿是空的"
                        last_frame = None
                        continue
                    if not target:
                        notice = "没有目标 pane：先去聚焦一个 pane，再按 alt+enter"
                        last_frame = None
                        continue
                    if translation:
                        fill_translation(target, draft, translation)
                        continue
                    stage = "running"
                    notice = ""
                    deadline = time.time() + TRANSLATE_TIMEOUT
                    last_frame = None
                    debug("translate", target, "draft", draft)
                    try:
                        proc = start_translate(draft, target)
                        request_meta = (target, draft)
                    except OSError as exc:
                        stage = "idle"
                        notice = f"翻译命令起不来：{exc}"
                        proc = None
                        log_request("draft", False, target, len(draft), detail=notice)
                    continue
                if isinstance(token, tuple) and token[0] == "paste":
                    text = token[1].replace("\r\n", "\n").replace("\r", "\n")
                    draft = draft[:cursor] + text + draft[cursor:]
                    cursor += len(text)
                    translation = ""
                    save_draft(draft_target, draft, cursor)
                    last_frame = None
                    continue
                if isinstance(token, str) and token not in CONTROL_TOKENS:
                    if all(ord(ch) >= 32 or ch == "\n" for ch in token):
                        draft = draft[:cursor] + token + draft[cursor:]
                        cursor += len(token)
                        translation = ""
                        save_draft(draft_target, draft, cursor)
                        last_frame = None
    finally:
        save_draft(draft_target, draft, cursor, translation)
        tracker.stop()
        if proc is not None:
            stop_translate(proc)
        if auto_proc is not None:
            stop_translate(auto_proc)
        if card_proc is not None:
            stop_translate(card_proc)
        close_if_mine(key, me)
    return 0


def main() -> int:
    command = sys.argv[1] if len(sys.argv) > 1 else "view"
    if command == "toggle":
        return toggle()
    if command == "view":
        return view()
    print(f"rail: unknown command {command}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except KeyboardInterrupt:
        raise SystemExit(130)

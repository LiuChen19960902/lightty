"""验证 Pi / Claude Code / Codex / Agy 的会话定位与最新回复提取。"""
import json
import os
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

from test_regressions import rail


def write_jsonl(path: Path, rows: list[dict]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(json.dumps(row, ensure_ascii=False) for row in rows) + "\n", encoding="utf-8")


class ReplySourceTests(unittest.TestCase):
    def setUp(self):
        rail._PROC_AGENT_CACHE.clear()

    def test_codex_resolves_by_session_id_and_skips_commentary(self):
        with tempfile.TemporaryDirectory() as tmp:
            codex_home = Path(tmp) / ".codex"
            older = codex_home / "sessions/2026/11/19/rollout-2026-11-19T10-00-00-sid-123.jsonl"
            newer = codex_home / "sessions/2026/11/20/rollout-2026-11-20T10-00-00-sid-123_cont-456.jsonl"
            write_jsonl(older, [
                {"type": "session_meta", "payload": {"id": "sid-123", "cwd": "/work"}},
                {"type": "response_item", "payload": {
                    "type": "message", "role": "assistant", "id": "msg_old", "phase": "final_answer",
                    "status": "completed", "content": [{"type": "output_text", "text": "Old answer"}],
                }},
            ])
            os.utime(older, (1000, 1000))
            write_jsonl(newer, [
                {"type": "session_meta", "payload": {"id": "sid-123", "cwd": "/work"}},
                {"type": "response_item", "payload": {
                    "type": "message", "role": "assistant", "id": "msg_final", "phase": "final_answer",
                    "status": "completed", "content": [{"type": "output_text", "text": "Final Codex reply."}],
                }},
                {"type": "event_msg", "payload": {
                    "type": "task_complete", "turn_id": "turn_1", "last_agent_message": "Final Codex reply.",
                }},
                {"type": "response_item", "payload": {
                    "type": "message", "role": "assistant", "id": "msg_mid", "phase": "commentary",
                    "status": "completed", "content": [{"type": "output_text", "text": "Checking files..."}],
                }},
            ])
            info = {"agent": "codex", "cwd": "/work", "agent_session": {"kind": "id", "value": "sid-123"}}
            with patch.dict(os.environ, {"CODEX_HOME": str(codex_home)}), patch.multiple(
                rail, pane_info=lambda _: info, pane_process_info=lambda _: {},
            ):
                reply, err = rail.latest_reply("w1:p1")
            self.assertEqual(err, "")
            self.assertEqual(reply, {"id": "msg_final", "text": "Final Codex reply."})

    def test_codex_cwd_fallback_skips_subagent_and_uses_task_complete_fallback(self):
        with tempfile.TemporaryDirectory() as tmp:
            codex_home = Path(tmp) / ".codex"
            main_file = codex_home / "sessions/2026/11/20/rollout-2026-11-20T09-00-00-main-1.jsonl"
            sub_file = codex_home / "sessions/2026/11/20/rollout-2026-11-20T09-05-00-sub-1.jsonl"
            write_jsonl(main_file, [
                {"type": "session_meta", "payload": {"id": "main-1", "cwd": tmp, "source": "vscode"}},
                {"type": "event_msg", "payload": {
                    "type": "task_complete", "turn_id": "turn_fallback", "last_agent_message": "Main task done.",
                }},
            ])
            os.utime(main_file, (1000, 1000))
            write_jsonl(sub_file, [
                {"type": "session_meta", "payload": {
                    "id": "sub-1", "cwd": tmp, "parent_thread_id": "main-1", "source": {"subagent": "review"},
                }},
                {"type": "response_item", "payload": {
                    "type": "message", "role": "assistant", "id": "msg_sub", "phase": "final_answer",
                    "status": "completed", "content": [{"type": "output_text", "text": "Subagent noise"}],
                }},
            ])
            os.utime(sub_file, (2000, 2000))
            info = {"agent": "codex", "cwd": tmp}
            with patch.dict(os.environ, {"CODEX_HOME": str(codex_home)}), patch.multiple(
                rail, pane_info=lambda _: info, pane_process_info=lambda _: {},
            ):
                reply, err = rail.latest_reply("w1:p1")
            self.assertEqual(err, "")
            self.assertEqual(reply, {"id": "turn_fallback", "text": "Main task done."})

    def test_agy_skips_tool_steps_and_expands_truncated_content_from_full_log(self):
        with tempfile.TemporaryDirectory() as tmp:
            logs_dir = Path(tmp) / "antigravity-cli/brain/conv-abc/.system_generated/logs"
            compact = logs_dir / "transcript.jsonl"
            full = logs_dir / "transcript_full.jsonl"
            write_jsonl(compact, [
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "run"}], "content": "working"},
                {"step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Short preview...", "truncated_fields": ["content"]},
                {"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "read"}], "content": ""},
            ])
            write_jsonl(full, [
                {"step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Full untruncated Antigravity answer."},
            ])
            info = {"agent": "agy", "agent_session": {"kind": "path", "value": str(compact)}}
            with patch.multiple(rail, pane_info=lambda _: info, pane_process_info=lambda _: {}):
                reply, err = rail.latest_reply("w1:p1")
            self.assertEqual(err, "")
            self.assertEqual(reply, {"id": "agy:conv-abc:2", "text": "Full untruncated Antigravity answer."})

    def test_agy_bin_process_and_fd_fallback_detects_agent_and_transcript(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "antigravity-cli"
            compact = base / "brain/11111111-2222-3333-4444-555555555555/.system_generated/logs/transcript.jsonl"
            write_jsonl(compact, [
                {"step_index": 7, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Hello from agy-bin."},
            ])
            lock_path = str(base / "presence/11111111-2222-3333-4444-555555555555.lock")
            info = {"pane_id": "w1:p1", "cwd": tmp}
            proc_info = {"foreground_processes": [{"pid": 4242, "name": "agy-bin", "argv": ["/usr/local/bin/agy-bin"]}]}
            with patch.multiple(
                rail,
                pane_info=lambda _: info,
                pane_process_info=lambda _: proc_info,
                _proc_fd_targets=lambda pid: [lock_path] if pid == 4242 else [],
            ):
                label, _, supports = rail.describe_target("w1:p1")
                reply, err = rail.latest_reply("w1:p1")
            self.assertEqual(label, "agy w1:p1")
            self.assertTrue(supports)
            self.assertEqual(err, "")
            self.assertEqual(reply, {"id": "agy:11111111-2222-3333-4444-555555555555:7", "text": "Hello from agy-bin."})

    def test_claude_groups_message_blocks_skips_tool_use_and_sidechain(self):
        with tempfile.TemporaryDirectory() as tmp:
            claude_dir = Path(tmp) / ".claude"
            work_dir = Path(tmp) / "work"
            work_dir.mkdir()
            slug = rail._claude_project_slug(str(work_dir))
            session_file = claude_dir / "projects" / slug / "sess-999.jsonl"
            write_jsonl(session_file, [
                {"type": "assistant", "isSidechain": False, "uuid": "u1", "message": {
                    "id": "msg_done", "role": "assistant", "stop_reason": "end_turn",
                    "content": [{"type": "thinking", "thinking": "hmm"}],
                }},
                {"type": "assistant", "isSidechain": False, "uuid": "u2", "message": {
                    "id": "msg_done", "role": "assistant", "stop_reason": "end_turn",
                    "content": [{"type": "text", "text": "Part 1."}],
                }},
                {"type": "assistant", "isSidechain": False, "uuid": "u3", "message": {
                    "id": "msg_done", "role": "assistant", "stop_reason": "end_turn",
                    "content": [{"type": "text", "text": "Part 2."}],
                }},
                {"type": "assistant", "isSidechain": True, "uuid": "u_side", "message": {
                    "id": "msg_side", "role": "assistant", "stop_reason": "end_turn",
                    "content": [{"type": "text", "text": "Subagent text"}],
                }},
                {"type": "assistant", "isSidechain": False, "uuid": "u4", "message": {
                    "id": "msg_tool", "role": "assistant", "stop_reason": "tool_use",
                    "content": [{"type": "text", "text": "Let me inspect..."}],
                }},
                {"type": "assistant", "isSidechain": False, "uuid": "u5", "message": {
                    "id": "msg_tool", "role": "assistant", "stop_reason": "tool_use",
                    "content": [{"type": "tool_use", "name": "Bash"}],
                }},
            ])
            sessions_dir = claude_dir / "sessions"
            sessions_dir.mkdir(parents=True)
            (sessions_dir / "7777.json").write_text(json.dumps({"pid": 7777, "sessionId": "sess-999", "cwd": str(work_dir)}))
            info = {"agent": "claude", "agent_status": "idle", "foreground_cwd": str(work_dir)}
            proc_info = {"foreground_processes": [{"pid": 7777, "name": "claude", "argv": ["claude"], "cwd": str(work_dir)}]}
            with patch.multiple(
                rail,
                pane_info=lambda _: info,
                pane_process_info=lambda _: proc_info,
                _proc_environ=lambda pid: {"CLAUDE_CONFIG_DIR": str(claude_dir)} if pid == 7777 else {},
            ):
                reply, err = rail.latest_reply("w1:p1")
            self.assertEqual(err, "")
            self.assertEqual(reply, {"id": "msg_done", "text": "Part 1.\nPart 2."})

    def test_claude_working_skips_incomplete_streaming_reply(self):
        with tempfile.TemporaryDirectory() as tmp:
            session_file = Path(tmp) / "sess.jsonl"
            write_jsonl(session_file, [
                {"type": "assistant", "isSidechain": False, "uuid": "u1", "message": {
                    "id": "msg_prev", "role": "assistant", "stop_reason": "end_turn",
                    "content": [{"type": "text", "text": "Completed reply"}],
                }},
                {"type": "assistant", "isSidechain": False, "uuid": "u2", "message": {
                    "id": "msg_stream", "role": "assistant", "stop_reason": None,
                    "content": [{"type": "text", "text": "Half-written..."}],
                }},
            ])
            info = {"agent": "claude", "agent_status": "working", "agent_session": {"kind": "path", "value": str(session_file)}}
            with patch.multiple(rail, pane_info=lambda _: info, pane_process_info=lambda _: {}):
                reply, err = rail.latest_reply("w1:p1")
            self.assertEqual(err, "")
            self.assertEqual(reply, {"id": "msg_prev", "text": "Completed reply"})

    def test_agy_ignores_historical_conversation_db_without_presence_lock(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "antigravity-cli"
            stale = base / "brain/88888888-2222-3333-4444-555555555555/.system_generated/logs/transcript.jsonl"
            write_jsonl(stale, [
                {"step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Old unrelated reply."},
            ])
            db_path = str(base / "conversations/88888888-2222-3333-4444-555555555555.db")
            info = {"pane_id": "w1:p1", "cwd": tmp}
            proc_info = {"foreground_processes": [{"pid": 4242, "name": "agy-bin", "argv": ["/usr/local/bin/agy-bin"]}]}
            with patch.multiple(
                rail,
                pane_info=lambda _: info,
                pane_process_info=lambda _: proc_info,
                _proc_fd_targets=lambda pid: [db_path] if pid == 4242 else [],
            ):
                reply, err = rail.latest_reply("w1:p1")
            self.assertIsNone(reply)
            self.assertIn("找不到 agy 会话文件", err)

    def test_agy_uses_agent_session_agent_and_id_when_pane_agent_is_absent(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "antigravity-cli"
            compact = base / "brain/31044634-ddaa-4657-90f4-7667b09aa42d/.system_generated/logs/transcript.jsonl"
            write_jsonl(compact, [
                {"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Hook-reported Agy reply."},
            ])
            info = {
                "pane_id": "w1:p1",
                "cwd": tmp,
                "agent_session": {"agent": "agy", "kind": "id", "value": "31044634-ddaa-4657-90f4-7667b09aa42d"},
            }
            with patch.dict(os.environ, {"AGY_DATA_DIR": str(base)}), patch.multiple(
                rail, pane_info=lambda _: info, pane_process_info=lambda _: {},
            ):
                label, _, supports = rail.describe_target("w1:p1")
                reply, err = rail.latest_reply("w1:p1")
            self.assertEqual(label, "agy w1:p1")
            self.assertTrue(supports)
            self.assertEqual(err, "")
            self.assertEqual(reply, {"id": "agy:31044634-ddaa-4657-90f4-7667b09aa42d:1", "text": "Hook-reported Agy reply."})

    def test_unsupported_agent_reports_supported_list(self):
        info = {"pane_id": "w1:p1", "agent": "gemini", "cwd": "/tmp"}
        with patch.multiple(rail, pane_info=lambda _: info, pane_process_info=lambda _: {}):
            _, _, supports = rail.describe_target("w1:p1")
            reply, err = rail.latest_reply("w1:p1")
        self.assertFalse(supports)
        self.assertIsNone(reply)
        self.assertIn("claude", err)
        self.assertIn("codex", err)
        self.assertIn("agy", err)


if __name__ == "__main__":
    unittest.main()

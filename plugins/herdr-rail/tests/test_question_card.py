"""验证 Claude 问题卡（AskUserQuestion / 权限卡）的提取、去重和展示标签。"""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from test_regressions import rail
from test_reply_sources import write_jsonl


def assistant_tool_use(tid: str, inp: dict, name: str = "AskUserQuestion") -> dict:
    return {
        "type": "assistant",
        "message": {
            "role": "assistant",
            "content": [{"type": "tool_use", "id": tid, "name": name, "input": inp}],
        },
    }


def tool_result(tid: str) -> dict:
    return {
        "type": "user",
        "message": {
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": tid, "content": "ok"}],
        },
    }


SAMPLE_INPUT = {
    "questions": [
        {
            "question": "Where should we go?",
            "header": "Trip",
            "multiSelect": False,
            "options": [
                {"label": "Mountain cabin", "description": "Quiet and cold."},
                {"label": "Beach resort", "description": "Sunny and warm."},
            ],
        },
        {
            "question": "Pick activities",
            "header": "Activity",
            "multiSelect": True,
            "options": [
                {"label": "Hiking", "description": "On foot."},
            ],
        },
    ]
}


class QuestionCardTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.jsonl = Path(self.tmp.name) / "session.jsonl"
        self.base_rows = [
            {"type": "user", "message": {"role": "user", "content": "hi"}},
            assistant_tool_use("toolu_old", {"questions": SAMPLE_INPUT["questions"][:1]}),
            tool_result("toolu_old"),
            assistant_tool_use("toolu_bash", {"command": "ls"}, name="Bash"),
            tool_result("toolu_bash"),
        ]
        write_jsonl(self.jsonl, self.base_rows)

    def test_pending_question_detected_and_answered_cleared(self):
        write_jsonl(self.jsonl, self.base_rows + [assistant_tool_use("toolu_1", SAMPLE_INPUT)])
        pend = rail._pending_ask_from_jsonl(str(self.jsonl))
        self.assertIsNotNone(pend)
        self.assertEqual(pend["id"], "toolu_1")
        text = rail._format_ask_input(pend["input"])
        self.assertIn("Question 1 (Trip):", text)
        self.assertIn("Question 2 (Activity) [multi-select]:", text)
        self.assertIn("1. Mountain cabin", text)
        self.assertIn("2. Beach resort", text)

        write_jsonl(self.jsonl, self.base_rows + [
            assistant_tool_use("toolu_1", SAMPLE_INPUT),
            tool_result("toolu_1"),
        ])
        self.assertIsNone(rail._pending_ask_from_jsonl(str(self.jsonl)))

    def test_non_ask_last_tool_and_sidechain_are_ignored(self):
        write_jsonl(self.jsonl, self.base_rows + [assistant_tool_use("toolu_2", {"command": "ls"}, name="Bash")])
        self.assertIsNone(rail._pending_ask_from_jsonl(str(self.jsonl)))
        sidechain = assistant_tool_use("toolu_side", SAMPLE_INPUT)
        sidechain["isSidechain"] = True
        write_jsonl(self.jsonl, self.base_rows + [sidechain])
        self.assertIsNone(rail._pending_ask_from_jsonl(str(self.jsonl)))

    def test_latest_question_card_uses_claude_session_and_dedupes_by_last_card_id(self):
        write_jsonl(self.jsonl, self.base_rows + [assistant_tool_use("toolu_1", SAMPLE_INPUT)])
        with patch.object(rail, "pane_info", return_value={"agent": "claude", "agent_status": "blocked"}), \
             patch.object(rail, "pane_process_info", return_value={}), \
             patch.object(rail, "_resolve_claude_session", return_value=str(self.jsonl)):
            card, why = rail.latest_question_card("P1")
        self.assertIsNotNone(card, why)
        self.assertEqual(card["id"], "toolu_1")
        self.assertEqual(card["card_kind"], "ask")

    def test_other_tool_or_permission_prompt_is_never_translated(self):
        # Bash 命令作为最后 tool_use 时不触发；即使 agent_status 是 blocked 也不读屏幕兜底
        write_jsonl(self.jsonl, self.base_rows)
        with patch.object(rail, "pane_info", return_value={"agent": "claude", "agent_status": "blocked"}), \
             patch.object(rail, "pane_process_info", return_value={}), \
             patch.object(rail, "_resolve_claude_session", return_value=str(self.jsonl)), \
             patch.object(rail, "herdr_run") as run_mock:
            card, why = rail.latest_question_card("P1")
        self.assertIsNone(card)
        self.assertFalse(any("read" in c.args[0] for c in run_mock.call_args_list if c.args))

    def test_flow_divider_arrows_direction_color_and_width(self):
        import re as _re
        ansi_re = _re.compile(r"\x1b\[[0-9;]*m")
        for kind, ch, hi in (("send", "<", "\x1b[1;92m"), ("back", ">", "\x1b[1;94m")):
            line = rail.render_flow_divider(kind, tick=2, width=64, tag=" ↑上面还有 5 行 ")
            plain = ansi_re.sub("", line)
            self.assertEqual(sum(rail.char_width(c) for c in plain), 64)
            expected = "── ↑上面还有 5 行 " + ch * 8
            self.assertTrue(plain.startswith("── ↑上面还有 5 行 " + ch * 8 + "─"))
            self.assertNotIn("正在", plain)  # 不含中文提示文字
            self.assertIn(hi, line)
            self.assertIn("\x1b[0m", line)
        # 宽度不足时也能安全截断不报错
        tiny = rail.render_flow_divider("send", tick=1, width=20, tag=" ↑上面还有 5 行 ")
        self.assertEqual(sum(rail.char_width(c) for c in ansi_re.sub("", tiny)), 20)

    def test_card_history_label_and_user_only_filter(self):
        fake_state = Path(self.tmp.name) / "state"
        with patch.dict("os.environ", {"HERDR_PLUGIN_STATE_DIR": str(fake_state)}):
            rail.append_history("P1", "Question 1", "问题 1", kind="card", reply_id="toolu_1")
            rail.append_history("P1", "hello", "你好", kind="ai", reply_id="m1")
            rail.append_history("P1", "中文草稿", "English draft", kind="user")
            self.assertEqual(rail.last_card_id("P1"), "toolu_1")
            user_turns = rail.recent_history("P1", 10, user_only=True)
            self.assertEqual(len(user_turns), 1)
            self.assertEqual(user_turns[0]["kind"], "user")
            middle = "\n".join(rail.middle_lines("idle", rail.recent_history("P1", 10), "", 80, "·"))
            self.assertIn("问 ›", middle)
            self.assertIn("AI ›", middle)


if __name__ == "__main__":
    unittest.main()

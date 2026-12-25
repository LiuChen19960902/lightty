"""运行真实控制循环，替换 Herdr 与翻译服务这两个外部边界。"""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
SOURCE = Path(os.environ.get('RAIL_SOURCE_PATH', Path(__file__).resolve().parents[1] / 'bin/rail.py'))
spec = importlib.util.spec_from_file_location('rail_test', SOURCE)
rail = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rail)


def read_request_log(folder):
    """读出 run_view 写下的 translate.log；没有文件就是空列表。"""
    path = Path(folder) / 'translate.log'
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding='utf-8').splitlines()]


def run_view(events, *, auto=False, ready_at=3, timeout=180, send_errors=(),
             state_dir=None, reply_text='Hello', reply_fn=None, reply_results=(), initial_history=(),
             draft_results=(), cols=80):
    state = SimpleNamespace(tick=0, now=100., target='A', dirty=False, starts=[], sends=[],
                            history=list(initial_history), frames=[], snapshots=[], stops=[])
    errors = iter(send_errors)
    results = iter(reply_results)
    drafts = iter(draft_results)

    class Job:
        def __init__(self, kind):
            self.kind = kind
            self.draft_result = next(drafts, None) if kind == 'user' else None
            self.reply_result = next(results, None) if kind == 'ai' else None

        def elapsed(self):
            return 0.25
        @property
        def completed(self):
            if self.kind == 'user' and self.draft_result is not None:
                return self.draft_result
            if self.kind == 'user' and ready_at is not None and state.tick >= ready_at:
                return subprocess.CompletedProcess([], 0, b'English translation', b'')
            return self.reply_result

    class Tracker:
        def __init__(self, *args):
            self.reply_due = threading.Event()
            self.card_due = threading.Event()
        def start(self):
            pass
        def stop(self):
            pass
        def target(self):
            return state.target
        def take_dirty(self):
            value, state.dirty = state.dirty, False
            return value
        def take_reply_due(self):
            value = self.reply_due.is_set()
            self.reply_due.clear()
            return value
        def take_card_due(self):
            value = self.card_due.is_set()
            self.card_due.clear()
            return value

    class Screen:
        fd, rows = -1, 30
        cols = 80
        def __enter__(self):
            return self
        def __exit__(self, *args):
            pass
        def measure(self):
            pass
        def draw(self, header, middle, draft, footer, offset, status='', **kwargs):
            bottom = max(0, len(middle) - 18)
            clamped = max(0, min(offset, bottom))
            state.frames.append(dict(header=header, middle=list(middle), draft=list(draft), footer=footer,
                                     status=status, offset=clamped))
            return clamped, clamped >= bottom

    Screen.cols = cols

    def read_token(*args):
        if state.tick >= len(events):
            raise AssertionError('控制循环没有按预期退出')
        event = events[state.tick]
        if not isinstance(event, dict):
            event = {'token': event}
        state.snapshots.append(dict(now=state.now, stops=len(state.stops)))
        state.tick += 1
        state.now += event.get('advance', 0)
        if 'target' in event:
            state.target = event['target']
            state.dirty = True
        return event.get('token')

    def start_user(draft, target):
        state.starts.append(('user', target, draft))
        return Job('user')

    def start_reply(text):
        state.starts.append(('ai', state.target, text))
        return Job('ai')

    def send_text(target, text):
        state.sends.append((target, text))
        return next(errors, '')

    def append_history(target, draft, translation, kind='user', reply_id=''):
        state.history.append(dict(target=target, draft=draft, translation=translation, kind=kind, reply_id=reply_id))

    def get_recent_history(target, rounds, user_only=False):
        if rounds <= 0:
            return []
        picked = []
        for row in reversed(state.history):
            if row['target'] != target:
                continue
            if row.get('kind') == 'clear':
                break
            if user_only and row.get('kind') == 'ai':
                continue
            picked.append(row)
            if len(picked) >= rounds:
                break
        picked.reverse()
        return picked

    with contextlib.ExitStack() as stack:
        folder = state_dir or stack.enter_context(tempfile.TemporaryDirectory())
        stack.enter_context(patch.dict(os.environ, {'HERDR_PLUGIN_STATE_DIR': str(folder), 'HERDR_PANE_ID': 'rail',
                                                  'RAIL_TARGET': 'A', 'RAIL_TAB_KEY': 'test'}))
        stack.enter_context(patch.multiple(
            rail, TargetTracker=Tracker, Screen=Screen, read_token=read_token,
            pane_info=lambda target: {'tab_id': 'test', 'workspace_id': 'test', 'agent': 'pi'} if target else {},
            close_if_mine=lambda *args: None,
            recent_history=get_recent_history,
            last_ai_reply_id=lambda target: '',
            latest_reply=reply_fn or (lambda target: ({'id': 'reply-1', 'text': reply_text}, '')),
            start_translate=start_user, start_reply_translate=start_reply, send_text=send_text,
            append_history=append_history, stop_translate=lambda job: state.stops.append((state.now, job.kind)),
            describe_target=lambda target: (target, '', True), time=SimpleNamespace(time=lambda: state.now),
            AUTO_REPLY=auto, TRANSLATE_TIMEOUT=timeout,
            AUTO_CARD=False, latest_question_card=lambda target: (None, 'disabled in reply tests'),
        ))
        if rail.view() != 0:
            raise AssertionError('控制循环异常退出')
    return state


class TranslationContextTests(unittest.TestCase):
    def test_five_user_turns_and_english_agent_context(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ, {'HERDR_PLUGIN_STATE_DIR': folder}), \
                patch.object(rail, 'HISTORY_ROUNDS', 5):
            for index in range(6):
                rail.append_history('A', f'中文草稿{index}', f'English translation {index}', kind='user')
            rail.append_history('A', 'Agent English original', 'rail 中文回译', kind='ai', reply_id='r1')
            captured = {}
            def capture(text, env):
                captured.update(text=text, env=env)
                return SimpleNamespace()
            with patch.object(rail, 'TranslationJob', capture):
                rail.start_translate('当前中文草稿', 'A')
        turns = json.loads(captured['env']['POLYGLOT_HISTORY'])
        self.assertEqual([turn['draft'] for turn in turns], [f'中文草稿{i}' for i in range(1, 6)])
        self.assertEqual(captured['env']['POLYGLOT_AGENT_CONTEXT'], 'Agent English original')
        self.assertNotIn('rail 中文回译', captured['env']['POLYGLOT_AGENT_CONTEXT'])

    def test_agent_context_strips_truncation_notice_and_rejects_mixed_reply(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ, {'HERDR_PLUGIN_STATE_DIR': folder}):
            rail.append_history('A', 'English original\n…（仅翻译原文前 3500 字）', '中文回译', kind='ai')
            self.assertEqual(rail.agent_context('A'), 'English original')
            rail.append_history('A', 'Latest reply 有中文', '最新中文回译', kind='ai')
            self.assertEqual(rail.agent_context('A'), '')

    def test_clear_history_hides_old_records_without_deleting_file(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ, {'HERDR_PLUGIN_STATE_DIR': folder}):
            rail.append_history('A', 'Old A', '旧 A', kind='ai')
            rail.append_history('B', 'Other pane', '其他 pane', kind='ai')
            rail.clear_history('A')
            self.assertEqual(rail.recent_history('A', 30), [])
            self.assertEqual([row['draft'] for row in rail.recent_history('B', 30)], ['Other pane'])
            rail.append_history('A', 'New A', '新 A', kind='ai')
            self.assertEqual([row['draft'] for row in rail.recent_history('A', 30)], ['New A'])
            self.assertIn('Old A', rail.history_path().read_text(encoding='utf-8'))

    def test_reply_translation_drops_draft_context(self):
        captured = {}
        def capture(text, env):
            captured.update(text=text, env=env)
            return SimpleNamespace()
        with patch.dict(os.environ, {'POLYGLOT_AGENT_CONTEXT': 'Agent context', 'POLYGLOT_HISTORY': '[]'}), \
                patch.object(rail, 'TranslationJob', capture):
            rail.start_reply_translate('Agent English reply')
        self.assertNotIn('POLYGLOT_AGENT_CONTEXT', captured['env'])
        self.assertNotIn('POLYGLOT_HISTORY', captured['env'])
        self.assertEqual(captured['env']['POLYGLOT_TARGET_LANGUAGE'], 'ZH')


class ControlLoopTests(unittest.TestCase):
    def test_translation_keeps_original_target(self):
        state = run_view(['检查 A', 'alt-enter', {'target': 'B'}, 'ctrl-q'])
        self.assertEqual(state.sends[0][0], 'A')
        self.assertEqual(state.history[0]['target'], 'A')

    def test_auto_reply_off_blocks_periodic_translation(self):
        state = run_view([{'advance': 16}, 'ctrl-q'], auto=False)
        self.assertEqual(state.starts, [])

    def test_auto_reply_off_blocks_focus_translation(self):
        state = run_view([{'target': 'B'}, 'ctrl-q'], auto=False)
        self.assertEqual(state.starts, [])

    def test_timeout_does_not_need_a_keypress(self):
        state = run_view(['超时测试', 'alt-enter', {'advance': 10}, None, 'ctrl-q', 'ctrl-q'], ready_at=None, timeout=1)
        self.assertGreater(state.snapshots[3]['stops'], 0)

    def test_failed_fill_reuses_translation(self):
        state = run_view(['重试测试', 'alt-enter', None, 'alt-enter', 'ctrl-q'], send_errors=['暂不可用'])
        self.assertEqual(len(state.starts), 1)
        self.assertEqual(len(state.sends), 2)

    def test_close_and_reopen_recovers_draft(self):
        with tempfile.TemporaryDirectory() as folder:
            run_view(['未完成的草稿', 'ctrl-q'], state_dir=folder)
            state = run_view(['ctrl-q'], state_dir=folder)
        self.assertIn('未完成的草稿', str(state.frames[0]['draft']))

    def test_ctrl_c_exits_when_idle(self):
        state = run_view(['ctrl-c'])
        self.assertEqual(state.tick, 1)

    def test_ctrl_q_cancels_running_job_and_exits(self):
        state = run_view(['草稿', 'alt-enter', 'ctrl-q'], ready_at=None)
        self.assertEqual(state.tick, 3)
        self.assertEqual(len(state.stops), 1)

    def test_manual_reply_translation_works_with_auto_off(self):
        state = run_view(['ctrl-t', 'ctrl-q'], auto=False)
        self.assertEqual([kind for kind, _, _ in state.starts], ['ai'])

    def test_ctrl_l_clears_translation_area_and_preserves_draft(self):
        history = [
            {'target': 'A', 'kind': 'ai', 'draft': 'Old A reply', 'translation': '旧 A 回复', 'reply_id': 'a1'},
            {'target': 'B', 'kind': 'ai', 'draft': 'Other pane reply', 'translation': '其他回复', 'reply_id': 'b1'},
        ]
        state = run_view(
            ['保留草稿', 'ctrl-l', {'target': 'B'}, {'target': 'A'}, 'ctrl-q'],
            initial_history=history,
        )
        self.assertEqual(state.history[-1]['kind'], 'clear')
        self.assertEqual(state.history[-1]['target'], 'A')
        self.assertIn('保留草稿', str(state.frames[-1]['draft']))
        self.assertNotIn('Old A reply', str(state.frames[-1]['middle']))
        self.assertNotIn('旧 A 回复', str(state.frames[-1]['middle']))
        self.assertEqual([row for row in state.history if row['target'] == 'B'], history[1:])

    def test_ctrl_l_key_is_mapped(self):
        read_fd, write_fd = os.pipe()
        try:
            os.write(write_fd, b'\x0c')
            self.assertEqual(rail.read_token(read_fd, 0.2), 'ctrl-l')
        finally:
            os.close(read_fd)
            os.close(write_fd)

    def test_auto_reply_stops_after_three_retries(self):
        pending = iter([
            {'id': 'old-a', 'text': 'Old answer'},
            {'id': 'new-a', 'text': 'Translate this once the service recovers.'},
        ])
        latest = {'id': 'new-a', 'text': 'Translate this once the service recovers.'}
        failed = subprocess.CompletedProcess([], 1, b'', b'HTTP 503')
        empty = subprocess.CompletedProcess([], 0, b'', b'')
        state = run_view(
            [{'advance': 4}, {'advance': 1}, {'advance': 1}, {'advance': 1},
             {'advance': 10}, None, 'ctrl-q'],
            auto=True, reply_fn=lambda target: (next(pending, latest), ''),
            reply_results=[failed, empty, failed, failed, failed],
        )
        self.assertEqual(state.starts, [('ai', 'A', latest['text'])] * 4)
        self.assertEqual(state.history, [])
        self.assertTrue(any('已重试 3 次' in frame['status'] for frame in state.frames))

    def test_auto_reply_retries_timeout_for_original_pane(self):
        latest = {'id': 'new-a', 'text': 'Keep this reply attached to pane A.'}
        pending = iter([{'id': 'old-a', 'text': 'Old answer'}])

        def reply(target):
            if target == 'B':
                return {'id': 'old-b', 'text': 'Existing reply in pane B.'}, ''
            return next(pending, latest), ''

        success = subprocess.CompletedProcess([], 0, '保留这条回复。'.encode(), b'')
        state = run_view(
            [{'advance': 4}, {'target': 'B', 'advance': 2}, {'advance': 1},
             {'target': 'A', 'advance': 4}, 'ctrl-q'],
            auto=True, timeout=1, reply_fn=reply, reply_results=[None, success],
        )
        self.assertEqual([text for _, _, text in state.starts], [latest['text']] * 2)
        self.assertEqual(len(state.stops), 1)
        self.assertEqual(state.history, [{
            'target': 'A', 'draft': latest['text'], 'translation': '保留这条回复。',
            'kind': 'ai', 'reply_id': latest['id'],
        }])

    def test_ctrl_t_retries_after_automatic_retries_are_exhausted(self):
        # 自动重试用尽后，同一条回复不会再自动触发；Ctrl+T 是唯一能再试一次的入口。
        latest = {'id': 'new-a', 'text': 'Translate this once the service recovers.'}
        pending = iter([{'id': 'old-a', 'text': 'Old answer'}])
        failed = subprocess.CompletedProcess([], 1, b'', b'curl: (28) Operation timed out after 18000 milliseconds')
        success = subprocess.CompletedProcess([], 0, '服务恢复后再翻译。'.encode(), b'')
        with tempfile.TemporaryDirectory() as folder:
            state = run_view(
                [{'advance': 4}, {'advance': 1}, {'advance': 1}, {'advance': 1}, 'ctrl-t', 'ctrl-q', 'ctrl-q'],
                auto=True, reply_fn=lambda target: (next(pending, latest), ''),
                reply_results=[failed, failed, failed, failed, success], state_dir=folder)
            log = read_request_log(folder)
        self.assertEqual(state.starts, [('ai', 'A', latest['text'])] * 5)
        self.assertEqual(len(state.history), 1)
        self.assertTrue(any('已重试 3 次' in frame['status'] and 'Ctrl+T' in frame['status'] for frame in state.frames))
        self.assertEqual([(row['ok'], row.get('attempt')) for row in log],
                         [(False, '1/4'), (False, '2/4'), (False, '3/4'), (False, '4/4'), (True, None)])

    def test_manual_reply_failure_retries_three_times(self):
        failed = subprocess.CompletedProcess([], 1, b'', b'HTTP 503')
        with tempfile.TemporaryDirectory() as folder:
            state = run_view(
                ['ctrl-t', {'advance': 1}, {'advance': 1}, {'advance': 1}, 'ctrl-q'],
                reply_results=[failed, failed, failed, failed], state_dir=folder)
            log = read_request_log(folder)
        self.assertEqual(len(state.starts), 4)
        self.assertEqual(state.history, [])
        self.assertEqual([row['attempt'] for row in log], ['1/4', '2/4', '3/4', '4/4'])
        self.assertTrue(any('已重试 3 次' in frame['status'] and 'Ctrl+T' in frame['status'] for frame in state.frames))

    def test_long_reply_is_sent_complete_to_backend(self):
        reply = 'A' * 3600
        state = run_view(['ctrl-t', 'ctrl-q'], auto=False, reply_text=reply)
        self.assertEqual(state.starts[0][2], reply)

    def test_open_and_first_switch_skip_existing_history_until_new_reply(self):
        replies = {'A': {'id': 'old-a', 'text': 'Old A'}, 'B': {'id': 'old-b', 'text': 'Old B'}}
        calls = 0

        def get_reply(target):
            nonlocal calls
            calls += 1
            return replies[target], ''

        def mutate_and_poll():
            # 1) 启动时已有 old-a；推进 4s 轮询不应翻译旧消息
            # 2) 切到 B 时已有 old-b；推进 4s 轮询不应翻译旧消息
            # 3) B 产生新回复 new-b；推进 4s 轮询应自动翻译 new-b
            return [
                {'advance': 4},
                None,
                {'target': 'B', 'advance': 4},
                None,
                'ctrl-q',
            ]

        state = run_view(mutate_and_poll(), auto=True, reply_fn=get_reply)
        self.assertEqual(state.starts, [])

        # 新回复到达后会自动翻译
        seq = iter([
            {'id': 'old-a', 'text': 'Old A'},
            {'id': 'new-a', 'text': 'Fresh reply after open'},
            {'id': 'new-a', 'text': 'Fresh reply after open'},
        ])
        last = {'id': 'new-a', 'text': 'Fresh reply after open'}
        state2 = run_view(
            [{'advance': 4}, None, 'ctrl-q'],
            auto=True,
            reply_fn=lambda target: (next(seq, last), ''),
        )
        self.assertEqual(state2.starts, [('ai', 'A', 'Fresh reply after open')])

    def test_auto_reply_only_translates_english_only_output(self):
        self.assertTrue(rail.is_english_only_reply("All tests pass — ready to merge! ✅"))
        self.assertFalse(rail.is_english_only_reply("测试全部通过。"))
        self.assertFalse(rail.is_english_only_reply("Updated rail.py，已完成。"))
        self.assertFalse(rail.is_english_only_reply("12345 ✅"))

        # 自动模式：先来中文/中英混合新回复（应跳过），再来纯英文新回复（应自动翻译）
        seq = iter([
            {'id': 'r0', 'text': 'Initial old reply'},
            {'id': 'r1', 'text': '这是一条中文新回复'},
            {'id': 'r2', 'text': 'Updated config，已完成'},
            {'id': 'r3', 'text': 'All checks passed in English.'},
        ])
        last = {'id': 'r3', 'text': 'All checks passed in English.'}
        state = run_view(
            [{'advance': 4}, {'advance': 4}, {'advance': 4}, None, 'ctrl-q'],
            auto=True,
            reply_fn=lambda target: (next(seq, last), ''),
        )
        self.assertEqual(state.starts, [('ai', 'A', 'All checks passed in English.')])

        # 手动 ctrl+t 仍可强制翻译包含中文的回复
        state_manual = run_view(
            ['ctrl-t', 'ctrl-q'],
            auto=False,
            reply_fn=lambda target: ({'id': 'r_mix', 'text': 'Fixed 配置文件 error.'}, ''),
        )
        self.assertEqual(state_manual.starts, [('ai', 'A', 'Fixed 配置文件 error.')])

    def test_up_down_scroll_history_by_5_when_draft_empty_or_single_line(self):
        long_records = [
            {'target': 'A', 'kind': 'ai', 'draft': f'Line {i}', 'translation': f'第 {i} 行'}
            for i in range(20)
        ]
        # 空草稿时 ↑ 每次上滚 5 行，↓ 下滚 5 行
        state = run_view(['up', 'up', 'down', 'ctrl-q'], initial_history=long_records)
        offsets = [f['offset'] for f in state.frames]
        self.assertGreater(offsets[0], 10)
        self.assertEqual(offsets[0] - offsets[1], 5)
        self.assertEqual(offsets[1] - offsets[2], 5)
        self.assertEqual(offsets[3] - offsets[2], 5)

    def test_up_down_moves_cursor_in_multiline_draft_without_scrolling(self):
        long_records = [
            {'target': 'A', 'kind': 'ai', 'draft': f'Line {i}', 'translation': f'第 {i} 行'}
            for i in range(20)
        ]
        state = run_view(['第一行', 'enter', '第二行', 'up', 'ctrl-q'], initial_history=long_records)
        # 多行草稿时按 ↑ 不改变历史滚动位置
        self.assertGreater(state.frames[0]['offset'], 0)
        self.assertEqual(state.frames[-1]['offset'], state.frames[0]['offset'])

    def test_up_down_and_pgup_scroll_while_running(self):
        long_records = [
            {'target': 'A', 'kind': 'ai', 'draft': f'Line {i}', 'translation': f'第 {i} 行'}
            for i in range(20)
        ]
        state = run_view(['测试', 'alt-enter', 'up', 'pgup', 'ctrl-q'], ready_at=None, initial_history=long_records)
        offsets = [f['offset'] for f in state.frames]
        self.assertLess(offsets[-1], offsets[0])

    def test_modified_pgup_pgdn_escape_sequences_are_parsed(self):
        for seq, expected in [(b'\x1b[5;2~', 'pgup'), (b'\x1b[6;5~', 'pgdn')]:
            r_fd, w_fd = os.pipe()
            try:
                os.write(w_fd, seq)
                self.assertEqual(rail.read_token(r_fd, 0.2), expected)
            finally:
                os.close(r_fd)
                os.close(w_fd)

    def test_cursor_can_insert_and_delete_inside_draft(self):
        state = run_view(['你好', 'left', '世', 'delete', 'ctrl-q'])
        self.assertIn('你世', str(state.frames[-1]['draft']))
        self.assertNotIn('好', str(state.frames[-1]['draft']))

    def test_switching_target_restores_each_draft(self):
        state = run_view(['A 的草稿', {'target': 'B'}, 'B 的草稿', {'target': 'A'}, 'ctrl-q'])
        self.assertIn('A 的草稿', str(state.frames[-1]['draft']))
        self.assertNotIn('B 的草稿', str(state.frames[-1]['draft']))

    def test_failed_fill_can_retry_after_reopening_without_model(self):
        with tempfile.TemporaryDirectory() as folder:
            run_view(['草稿', 'alt-enter', None, 'ctrl-q'], send_errors=['失败'], state_dir=folder)
            state = run_view(['alt-enter', 'ctrl-q'], state_dir=folder)
        self.assertEqual(state.starts, [])
        self.assertEqual(len(state.sends), 1)

    def test_request_log_keeps_draft_success_and_fill_failure(self):
        with tempfile.TemporaryDirectory() as folder:
            run_view(['日志里的草稿', 'alt-enter', None, 'ctrl-q'], send_errors=['暂不可用'], state_dir=folder)
            log = read_request_log(folder)
            mode = (Path(folder) / 'translate.log').stat().st_mode & 0o777
        self.assertEqual([(row['kind'], row['ok'], row['target'], row['chars']) for row in log],
                         [('draft', True, 'A', 6), ('fill', False, 'A', 19)])
        self.assertEqual(log[1]['detail'], '暂不可用')
        self.assertEqual(mode, 0o600)
        self.assertNotIn('日志里的草稿', json.dumps(log, ensure_ascii=False))
        self.assertNotIn('English translation', json.dumps(log, ensure_ascii=False))

    def test_request_log_records_backend_stderr_for_draft(self):
        failed = subprocess.CompletedProcess([], 1, b'', b'curl: (28) Operation timed out after 18000 milliseconds')
        with tempfile.TemporaryDirectory() as folder:
            run_view(['草稿', 'alt-enter', None, 'ctrl-q'], draft_results=[failed], state_dir=folder)
            log = read_request_log(folder)
        self.assertEqual(len(log), 1)
        self.assertEqual((log[0]['kind'], log[0]['ok']), ('draft', False))
        self.assertIn('curl: (28)', log[0]['detail'])
        self.assertEqual(log[0]['seconds'], 0.2)

    def test_request_log_records_rail_timeout_without_backend_output(self):
        with tempfile.TemporaryDirectory() as folder:
            run_view(['超时测试', 'alt-enter', {'advance': 10}, None, 'ctrl-q', 'ctrl-q'], ready_at=None, timeout=1,
                     state_dir=folder)
            log = read_request_log(folder)
        self.assertEqual(len(log), 1)
        self.assertFalse(log[0]['ok'])
        self.assertIn('rail 超过 1s', log[0]['detail'])

    def test_request_log_ignores_cancelled_draft(self):
        with tempfile.TemporaryDirectory() as folder:
            run_view(['草稿', 'alt-enter', 'esc', 'ctrl-q'], ready_at=None, state_dir=folder)
            self.assertEqual(read_request_log(folder), [])

    def test_request_log_records_each_reply_attempt(self):
        failed = subprocess.CompletedProcess([], 1, b'', b'HTTP 503')
        success = subprocess.CompletedProcess([], 0, '保留这条回复。'.encode(), b'')
        reply = {'id': 'new-a', 'text': 'Keep this reply attached to pane A.'}
        pending = iter([{'id': 'old-a', 'text': 'Old answer'}])
        # 首次附着时的基线是旧回复；之后才出现新回复，触发一次失败和一次重试成功。
        events = [{'advance': 4}, None, None, {'advance': 1}, None, None, 'ctrl-q', 'ctrl-q']
        with tempfile.TemporaryDirectory() as folder:
            run_view(events, auto=True, reply_fn=lambda target: (next(pending, reply), ''),
                     reply_results=[failed, success], state_dir=folder)
            log = read_request_log(folder)
        self.assertEqual([(row['kind'], row['ok'], row.get('attempt')) for row in log],
                         [('ai', False, '1/4'), ('ai', True, None)])
        self.assertIn('AI 回复翻译失败：HTTP 503', log[0]['detail'])
        self.assertEqual(log[1]['chars'], len(reply['text']))
        self.assertNotIn(reply['text'], json.dumps(log, ensure_ascii=False))

    def test_footer_and_status_name_the_shortcuts(self):
        # 按键只写在 README 里用户看不到：空闲时底栏要有 Ctrl+U，状态行要有 Ctrl+T。
        wide = run_view(['ctrl-q', 'ctrl-q'])
        self.assertIn('Ctrl+U 清草稿', wide.frames[-1]['footer'])
        self.assertIn('Ctrl+L 清屏', wide.frames[-1]['footer'])
        self.assertIn('Ctrl+T', wide.frames[-1]['status'])
        narrow = run_view(['ctrl-q', 'ctrl-q'], cols=48)
        self.assertIn('Ctrl+U 清草稿', narrow.frames[-1]['footer'])
        self.assertIn('Ctrl+L 清屏', narrow.frames[-1]['footer'])
        self.assertLessEqual(sum(rail.char_width(ch) for ch in narrow.frames[-1]['footer']), 48)
        tiny = run_view(['ctrl-q', 'ctrl-q'], cols=40)
        self.assertNotIn('Ctrl+U', tiny.frames[-1]['footer'])
        self.assertIn('Ctrl+L 清屏', tiny.frames[-1]['footer'])
        self.assertLessEqual(sum(rail.char_width(ch) for ch in tiny.frames[-1]['footer']), 40)

    def test_editing_draft_discards_cached_translation(self):
        state = run_view(['草稿', 'alt-enter', None, 'left', '新', 'alt-enter', 'ctrl-q'], send_errors=['失败'])
        self.assertEqual(len(state.starts), 2)
        self.assertEqual(state.starts[-1][2], '草新稿')


class RenderingTests(unittest.TestCase):
    def test_markdown_table_aligns_cjk_and_wraps_long_cells(self):
        text = (
            '| 名称 | 说明 |\n'
            '| :--- | ---: |\n'
            '| 中文 | 短 |\n'
            '| long | 这是一个很长的中文说明，需要自动换行 |'
        )
        lines = rail.turn_lines('AI › ', text, 34)
        self.assertTrue(any('┌' in line for line in lines))
        self.assertFalse(any(':---' in line for line in lines))
        self.assertEqual(sum('┼' in line for line in lines), 2)  # 表头边界 + 两个数据行之间的边界
        self.assertEqual(len({rail._display_width(line) for line in lines}), 1)
        self.assertLessEqual(rail._display_width(lines[0]), 34)
        compact = rail.re.sub(r'[\s│┌┬┐├┼┤└┴┘─]+', '', '\n'.join(lines))
        self.assertIn('这是一个很长的中文说明，需要自动换行', compact)

    def test_markdown_table_preserves_escaped_and_code_span_pipes(self):
        text = '| Key | Value |\n| --- | --- |\n| a\\|b | `x|y` |'
        rendered = '\n'.join(rail.turn_lines('AI › ', text, 48))
        self.assertIn('a|b', rendered)
        self.assertIn('`x|y`', rendered)

    def test_markdown_table_inside_code_fence_stays_verbatim(self):
        text = '```md\n| A | B |\n| --- | --- |\n| 1 | 2 |\n```'
        rendered = '\n'.join(rail.turn_lines('AI › ', text, 60))
        self.assertIn('| --- | --- |', rendered)
        self.assertNotIn('┌', rendered)

    def test_markdown_heading_and_bold_hide_markers_and_use_ansi(self):
        lines = rail.turn_lines('AI › ', '## 标题 ##\n普通 **加粗** 文本', 60)
        rendered = '\n'.join(lines)
        plain = rail.re.sub(r'\x1b\[[0-9;?]*[A-Za-z]', '', rendered)
        self.assertNotIn('##', plain)
        self.assertNotIn('**', plain)
        self.assertIn('标题', plain)
        self.assertIn('普通 加粗 文本', plain)
        self.assertIn('\x1b[1m标题\x1b[22m', rendered)
        self.assertIn('\x1b[1m加粗\x1b[22m', rendered)

    def test_markdown_bold_reopens_after_automatic_wrap(self):
        lines = rail.turn_lines('AI › ', '**' + '很长' * 20 + '**', 24)
        self.assertGreater(len(lines), 1)
        for line in lines:
            self.assertIn('\x1b[1m', line)
            self.assertIn('\x1b[22m', line)
            self.assertNotIn('**', line)

    def test_markdown_bold_keeps_table_columns_aligned(self):
        text = '| **名称** | 值 |\n| --- | ---: |\n| 中文 | **加粗** |'
        lines = rail.turn_lines('AI › ', text, 42)
        rendered = '\n'.join(lines)
        plain_lines = [rail.re.sub(r'\x1b\[[0-9;?]*[A-Za-z]', '', line) for line in lines]
        self.assertNotIn('**', '\n'.join(plain_lines))
        self.assertIn('\x1b[1m名称\x1b[22m', rendered)
        self.assertIn('\x1b[1m加粗\x1b[22m', rendered)
        self.assertEqual(len({rail._display_width(line) for line in plain_lines}), 1)

    def test_markdown_styling_skips_fenced_and_inline_code(self):
        text = '```md\n## 代码 **原样**\n```\n`行内 **原样**`'
        rendered = '\n'.join(rail.turn_lines('AI › ', text, 60))
        self.assertIn('## 代码 **原样**', rendered)
        self.assertIn('`行内 **原样**`', rendered)
        self.assertNotIn('\x1b[1m', rendered)

    def test_footer_fits_chinese_terminal_columns(self):
        screen = object.__new__(rail.Screen)
        screen.rows, screen.cols = 24, 48
        screen.measure = lambda: None
        footer = 'alt+enter 填入 · ctrl+t 译回复 · ↑↓ 滚动 · ctrl+u 清空 · ctrl+q 关 · 0 字'
        with contextlib.redirect_stdout(io.StringIO()) as buffer:
            screen.draw('rail', [], rail.draft_lines('', 48), footer, 0)
        for line in buffer.getvalue().split('\r\n'):
            plain = rail.re.sub(r'\x1b\[[0-9;?]*[A-Za-z]', '', line)
            self.assertLessEqual(sum(rail.char_width(char) for char in plain), screen.cols)

    def test_cursor_position_uses_chinese_display_width(self):
        lines, cursor, _ = rail.draft_layout('中文abc', 2, 48)
        self.assertEqual(cursor, (0, 4))
        self.assertIn('中文abc', lines[0])

    def test_up_down_follow_wrapped_draft_lines(self):
        text = '中文测试abcdefgh'
        _, (row, _), _ = rail.draft_layout(text, len(text), 10)
        moved = rail.move_cursor(text, len(text), 'up', 10)
        _, (new_row, _), _ = rail.draft_layout(text, moved, 10)
        self.assertEqual(new_row, row - 1)

    def test_small_and_resized_screens_keep_cursor_and_rows_inside(self):
        for rows, cols in [(6, 24), (18, 48), (24, 80)]:
            with self.subTest(rows=rows, cols=cols):
                screen = object.__new__(rail.Screen)
                screen.rows, screen.cols = rows, cols
                screen.measure = lambda: None
                text = '中文草稿' * 20
                draft, cursor, _ = rail.draft_layout(text, len(text) // 2, cols)
                with contextlib.redirect_stdout(io.StringIO()) as buffer:
                    screen.draw('rail 中文目标', ['历史'], draft, 'Alt+Enter 填入 · Ctrl+Q 关闭', 0,
                                status='AI 回复翻译仅支持 Pi', cursor=cursor)
                rendered = buffer.getvalue()
                self.assertLessEqual(len(rendered.split('\r\n')), rows)
                position = rail.re.findall(r'\x1b\[(\d+);(\d+)H', rendered)[-1]
                self.assertLessEqual(int(position[0]), rows)
                self.assertLessEqual(int(position[1]), cols)

    def test_divider_shows_scroll_indicator_within_terminal_width(self):
        screen = object.__new__(rail.Screen)
        screen.rows, screen.cols = 14, 48
        screen.measure = lambda: None
        middle = [f'line {i}' for i in range(60)]
        with contextlib.redirect_stdout(io.StringIO()) as buffer:
            screen.draw('rail', middle, rail.draft_lines('', 48), 'footer', 20, status='status')
        rendered = buffer.getvalue()
        self.assertIn('↑20行', rendered)
        self.assertIn('↓', rendered)
        for line in rendered.split('\r\n'):
            plain = rail.re.sub(r'\x1b\[[0-9;?]*[A-Za-z]', '', line)
            self.assertLessEqual(sum(rail.char_width(char) for char in plain), screen.cols)


class SubscriptionTests(unittest.TestCase):
    def test_target_change_has_only_one_short_reconnect_wait(self):
        waits = []
        recv_calls = 0
        class Stop:
            def is_set(self):
                return bool(waits) or recv_calls > 5
            def wait(self, seconds):
                waits.append(seconds)
        class Socket:
            def connect(self, path): pass
            def sendall(self, data): pass
            def settimeout(self, seconds): pass
            def recv(self, count):
                nonlocal recv_calls
                recv_calls += 1
                # herdr 实际推送下划线事件名（pane_focused），而不是点分订阅名。
                return b'{"event":"pane_focused","data":{"type":"pane_focused","pane_id":"B"}}\n'
            def close(self): pass
        tracker = rail.TargetTracker('rail', 'tab', 'test', 'A')
        tracker._stop = Stop()
        with patch.object(rail.socket, 'socket', return_value=Socket()), patch.multiple(
            rail, pane_info=lambda target: {'tab_id': 'tab'}, load_state=lambda key: {}, save_state=lambda *args: None,
        ):
            tracker._subscribe()
        self.assertEqual(tracker.target(), 'B')
        self.assertEqual(waits, [0.2])

    def test_underscore_status_events_and_socket_eof_reconnect_without_spinning(self):
        waits = []
        recv_calls = 0
        closed = []
        chunks = iter([
            rail.socket.timeout(),
            (
                b'{"event":"pane_agent_status_changed","data":{"type":"pane_agent_status_changed","pane_id":"A","agent_status":"idle"}}\n'
                b'{"event":"pane_agent_status_changed","data":{"type":"pane_agent_status_changed","pane_id":"A","agent_status":"blocked"}}\n'
            ),
            b'',  # 服务端重启或关闭 socket 触发 EOF
        ])
        class Stop:
            def is_set(self):
                return bool(waits) or recv_calls > 10
            def wait(self, seconds):
                waits.append(seconds)
        class Socket:
            def connect(self, path): pass
            def sendall(self, data): pass
            def settimeout(self, seconds): pass
            def recv(self, count):
                nonlocal recv_calls
                recv_calls += 1
                item = next(chunks, b'')
                if isinstance(item, BaseException):
                    raise item
                return item
            def close(self):
                closed.append(True)
        tracker = rail.TargetTracker('rail', 'tab', 'test', 'A')
        tracker._stop = Stop()
        with patch.object(rail.socket, 'socket', return_value=Socket()), patch.multiple(
            rail, pane_info=lambda target: {'tab_id': 'tab'}, load_state=lambda key: {}, save_state=lambda *args: None,
        ):
            tracker._subscribe()
        self.assertTrue(tracker.reply_due.is_set())
        self.assertTrue(tracker.card_due.is_set())
        self.assertEqual(recv_calls, 3, 'EOF 应立即退出内层循环重连，不得在断开的 socket 上空转')
        self.assertEqual(closed, [True])
        self.assertEqual(waits, [2.0])


if __name__ == '__main__':
    unittest.main()

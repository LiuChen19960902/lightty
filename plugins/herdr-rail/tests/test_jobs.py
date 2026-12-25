"""使用真实子进程验证大输出与取消，不访问模型服务。"""
import os
from pathlib import Path
import signal
import tempfile
import time
import unittest
from unittest.mock import patch

from test_regressions import rail


class TranslationJobTests(unittest.TestCase):
    def test_default_translate_bin_resolves_bundled_backend_and_honors_override(self):
        bundled = Path(__file__).resolve().parents[1] / 'bin/polyglot-translate'
        # 未设置 RAIL_TRANSLATE_BIN 时，默认使用插件同目录内置的 polyglot-translate，而不是硬编码 /root 路径
        self.assertEqual(Path(rail.TRANSLATE_BIN).resolve(), bundled.resolve())
        self.assertEqual(rail.resolve_translate_bin({}), str(bundled))
        self.assertEqual(rail.resolve_translate_bin({'RAIL_TRANSLATE_BIN': '   '}), str(bundled))
        self.assertEqual(
            rail.resolve_translate_bin({'RAIL_TRANSLATE_BIN': '/custom/translator'}),
            '/custom/translator',
        )
        # 若插件目录旁无内置脚本，则回退到 PATH 中的 polyglot-translate
        with tempfile.TemporaryDirectory() as folder:
            fake_bin_dir = Path(folder) / 'path-bin'
            fake_bin_dir.mkdir()
            fake_tool = fake_bin_dir / 'polyglot-translate'
            fake_tool.write_text('#!/bin/sh\necho ok\n', encoding='utf-8')
            fake_tool.chmod(0o755)
            empty_dir = Path(folder) / 'no-bundled'
            empty_dir.mkdir()
            self.assertEqual(
                rail.resolve_translate_bin({'PATH': str(fake_bin_dir)}, base_dir=empty_dir),
                str(fake_tool),
            )

    def test_output_larger_than_pipe_is_drained(self):
        with tempfile.TemporaryDirectory() as folder:
            helper = Path(folder) / 'large-output'
            helper.write_text('#!/bin/sh\ncat > /dev/null\nhead -c 200000 /dev/zero\n')
            helper.chmod(0o700)
            with patch.object(rail, 'TRANSLATE_BIN', str(helper)):
                job = rail.start_reply_translate('人工测试')
            try:
                self.assertTrue(job.done.wait(3), '后台读取未完成')
                self.assertEqual(job.completed.returncode, 0)
                self.assertEqual(len(job.completed.stdout), 200000)
            finally:
                if not job.done.is_set():
                    rail.stop_translate(job)

    def test_cancellation_stops_child_request(self):
        with tempfile.TemporaryDirectory() as folder:
            child_path = Path(folder) / 'child.pid'
            helper = Path(folder) / 'long-request'
            helper.write_text('#!/bin/sh\nsleep 30 &\necho $! > "$RAIL_TEST_CHILD_PID"\nwait\n')
            helper.chmod(0o700)
            with patch.object(rail, 'TRANSLATE_BIN', str(helper)), patch.dict(os.environ, {'RAIL_TEST_CHILD_PID': str(child_path)}):
                job = rail.start_reply_translate('取消测试')
            child = None
            try:
                until = time.monotonic() + 2
                while not child_path.exists() and time.monotonic() < until:
                    time.sleep(0.01)
                child = int(child_path.read_text())
                rail.stop_translate(job)
                self.assertTrue(job.done.wait(2))
                until = time.monotonic() + 2
                while time.monotonic() < until:
                    stat = Path(f'/proc/{child}/stat')
                    if not stat.exists() or stat.read_text().split()[2] == 'Z':
                        break
                    time.sleep(0.01)
                else:
                    self.fail('翻译子请求仍在运行')
            finally:
                rail.stop_translate(job)
                if child:
                    try:
                        os.kill(child, signal.SIGKILL)
                    except ProcessLookupError:
                        pass


if __name__ == '__main__':
    unittest.main()

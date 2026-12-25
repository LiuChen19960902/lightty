"""在真实伪终端中启动 Rail，通过隔离的外部适配器验证交互。"""
import fcntl
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import pty
import select
import shlex
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]


class TerminalTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.folder = Path(self.temp.name)
        self.context = {'focus': 'rail', 'hold': False, 'panes': {
            key: {'pane_id': key, 'tab_id': 'tab', 'workspace_id': 'work', 'agent': 'codex', 'cwd': '/tmp'}
            for key in ('A', 'B', 'rail')
        }}
        self.write_context()
        helper = ROOT / 'tests/helpers/transport.py'
        prefix = f'exec {shlex.quote(sys.executable)} -B {shlex.quote(str(helper))}'
        for name, suffix in [('herdr', ' "$@"'), ('translate', ' translate')]:
            path = self.folder / name
            path.write_text('#!/bin/sh\n' + prefix + suffix + '\n')
            path.chmod(0o700)
        self.proc = None
        self.fd = None
        self.output = b''

    def tearDown(self):
        self.close_app()
        self.temp.cleanup()

    def write_context(self):
        path = self.folder / 'context.json'
        tmp = path.with_suffix('.tmp')
        tmp.write_text(json.dumps(self.context))
        tmp.replace(path)

    def start_app(self, timeout='3', use_bundled_backend=False, extra_env=None):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 18, 48, 0, 0))
        env = dict(os.environ, HERDR_BIN_PATH=str(self.folder / 'herdr'), HERDR_PANE_ID='rail',
                   HERDR_PLUGIN_STATE_DIR=str(self.folder / 'state'), HERDR_SOCKET_PATH=str(self.folder / 'absent.sock'),
                   RAIL_TARGET='A', RAIL_TAB_KEY='test', RAIL_AUTO_REPLY='0', RAIL_POLL_SECONDS='.05',
                   RAIL_TRANSLATE_TIMEOUT=timeout, RAIL_TEST_DIR=str(self.folder), PYTHONDONTWRITEBYTECODE='1')
        if use_bundled_backend:
            for key in (
                'RAIL_TRANSLATE_BIN', 'TRANSLATE_BASE_URL', 'TRANSLATE_API_KEY',
                'TRANSLATE_MODEL', 'TRANSLATE_MODEL_FALLBACKS', 'POLYGLOT_LLM_ENV',
                'POLYGLOT_EN_PERSONA_FILE', 'POLYGLOT_REASONING_EFFORT',
            ):
                env.pop(key, None)
        else:
            env['RAIL_TRANSLATE_BIN'] = str(self.folder / 'translate')
        env.update(extra_env or {})
        self.output = b''
        self.proc = subprocess.Popen([sys.executable, '-B', str(ROOT / 'bin/rail.py'), 'view'],
                                     stdin=slave, stdout=slave, stderr=slave, env=env)
        os.close(slave)
        self.fd = master
        self.wait_for(lambda: b'\x1b[?2004h' in self.output and 'AI 回复：Ctrl+T 手动翻译'.encode() in self.output)

    def close_app(self):
        if self.proc is not None:
            if self.proc.poll() is None:
                os.write(self.fd, b'\x11')
                try:
                    self.proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait()
                self.assertEqual(self.proc.returncode, 0, self.output.decode(errors='replace')[-1000:])
            self.proc = None
        if self.fd is not None:
            os.close(self.fd)
            self.fd = None

    def wait_for(self, predicate, seconds=10):
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            if predicate():
                return
            if select.select([self.fd], [], [], .05)[0]:
                try:
                    chunk = os.read(self.fd, 65536)
                except OSError:
                    chunk = b''
                self.output += chunk
            if self.proc.poll() is not None:
                self.fail('Rail 提前退出：' + self.output.decode(errors='replace')[-1000:])
        self.fail('等待终端状态超时：' + self.output.decode(errors='replace')[-1000:])

    def paste(self, text):
        os.write(self.fd, b'\x1b[200~' + text.encode() + b'\x1b[201~')

    def records(self, name):
        path = self.folder / name
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def draft(self, target='A'):
        path = self.folder / f'state/drafts/{target}.json'
        return json.loads(path.read_text()).get('draft') if path.exists() else ''

    def test_edit_restore_visible_cursor_and_resize(self):
        self.start_app()
        self.assertIn(b'\x1b[?25h', self.output)
        self.paste('你好')
        os.write(self.fd, b'\x1b[D')
        self.paste('世')
        os.write(self.fd, b'\x1b[3~')
        self.wait_for(lambda: self.draft() == '你世')
        self.close_app()
        self.start_app()
        self.wait_for(lambda: '你世'.encode() in self.output)
        frames = self.output.count(b'\x1b[H\x1b[2J')
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
        self.wait_for(lambda: self.output.count(b'\x1b[H\x1b[2J') > frames)

    def test_real_job_keeps_original_target_when_focus_changes(self):
        self.context['hold'] = True
        self.write_context()
        self.start_app()
        self.paste('检查 A')
        os.write(self.fd, b'\x1b\r')
        self.wait_for(lambda: bool(self.records('started.jsonl')))
        self.context['focus'] = 'B'
        self.write_context()
        self.wait_for(lambda: b'codex B' in self.output)
        (self.folder / 'release').touch()
        self.wait_for(lambda: bool(self.records('sent.jsonl')))
        self.assertEqual(self.records('sent.jsonl'), [{'target': 'A', 'text': 'English translation'}])

    def test_timeout_fires_without_any_more_keys(self):
        self.context['hold'] = True
        self.write_context()
        self.start_app(timeout='.5')
        self.paste('等待超时')
        os.write(self.fd, b'\x1b\r')
        self.wait_for(lambda: '已放弃'.encode() in self.output)
        self.assertEqual(self.records('sent.jsonl'), [])
        self.assertEqual(self.draft(), '等待超时')

    def test_bundled_polyglot_translate_runs_end_to_end_without_env_override(self):
        captured = []

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                data = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                captured.append(data)
                body = json.dumps({
                    'choices': [{'message': {'content': '<translation>Check the build logs.</translation>'}}]
                }).encode()
                self.send_response(200)
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            xdg = self.folder / 'xdg'
            cfg_dir = xdg / 'polyglot-llm'
            cfg_dir.mkdir(parents=True)
            (cfg_dir / '.env').write_text(
                f'TRANSLATE_BASE_URL=http://127.0.0.1:{server.server_port}/v1\n'
                'TRANSLATE_API_KEY=local-e2e-test\n'
                'TRANSLATE_MODEL=e2e-model\n',
                encoding='utf-8',
            )
            (cfg_dir / 'persona-en.txt').write_text('E2E local persona.\n', encoding='utf-8')
            self.start_app(
                timeout='8',
                use_bundled_backend=True,
                extra_env={
                    'PATH': '/usr/bin:/bin',
                    'XDG_CONFIG_HOME': str(xdg),
                    'POLYGLOT_LLM_ENV': '',
                },
            )
            self.paste('检查构建日志')
            os.write(self.fd, b'\x1b\r')
            self.wait_for(lambda: bool(self.records('sent.jsonl')), seconds=10)
            self.assertEqual(self.records('sent.jsonl'), [{'target': 'A', 'text': 'Check the build logs.'}])
            self.assertEqual(len(captured), 1)
            self.assertEqual(captured[0]['model'], 'e2e-model')
            self.assertIn('E2E local persona.', captured[0]['messages'][0]['content'])
            self.assertTrue(captured[0]['messages'][-1]['content'].endswith('Translation:'))
        finally:
            server.shutdown()
            server.server_close()


if __name__ == '__main__':
    unittest.main()

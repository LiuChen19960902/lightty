"""验证 plugins/herdr-rail/install.sh 的一键安装契约（完全隔离 HOME/XDG/PATH，不访问外网）。"""
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import unittest

PLUGIN_DIR = Path(__file__).resolve().parents[1]
INSTALLER = PLUGIN_DIR / "install.sh"

FAKE_HERDR_SCRIPT = """#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

log_file = Path(os.environ["FAKE_HERDR_LOG"])
state_file = Path(os.environ["FAKE_HERDR_STATE"])
args = sys.argv[1:]
with log_file.open("a", encoding="utf-8") as fh:
    fh.write(json.dumps(args, ensure_ascii=False) + "\\n")

state = json.loads(state_file.read_text(encoding="utf-8")) if state_file.exists() else {"plugins": {}}

def save():
    state_file.write_text(json.dumps(state, ensure_ascii=False), encoding="utf-8")

if args == ["--version"]:
    print("herdr 0.9.5")
    sys.exit(0)
if args[:2] == ["plugin", "list"]:
    plugins = state["plugins"]
    print(f"{len(plugins)} plugins installed:")
    for pid, meta in plugins.items():
        print(f"- {pid} (rail) enabled [{meta['source']}]")
    sys.exit(0)
if args[:2] == ["plugin", "link"]:
    path = args[2]
    state["plugins"]["finecat.rail"] = {"source": f"local:{path}"}
    save()
    sys.exit(0)
if args[:2] == ["plugin", "install"]:
    repo = args[2]
    state["plugins"]["finecat.rail"] = {"source": f"github:{repo}"}
    save()
    sys.exit(0)
if args[:2] == ["plugin", "unlink"]:
    pid = args[2]
    if pid not in state["plugins"]:
        sys.stderr.write(f"not linked: {pid}\\n")
        sys.exit(1)
    del state["plugins"][pid]
    save()
    sys.exit(0)
if args[:2] == ["plugin", "uninstall"]:
    pid = args[2]
    if pid not in state["plugins"]:
        sys.stderr.write(f"not installed: {pid}\\n")
        sys.exit(1)
    del state["plugins"][pid]
    save()
    sys.exit(0)
if args[:2] == ["server", "reload-config"]:
    if os.environ.get("FAKE_HERDR_SERVER_RUNNING") == "1":
        sys.exit(0)
    sys.stderr.write("server not running\\n")
    sys.exit(1)
sys.stderr.write(f"unexpected herdr args: {args!r}\\n")
sys.exit(2)
"""


def build_isolated_bin(dest: Path, *, omit: tuple[str, ...] = ()) -> None:
    """在临时目录中链接基础系统命令，用于精确模拟缺失命令或无 herdr 环境。"""
    dest.mkdir(parents=True, exist_ok=True)
    needed = (
        "bash", "sh", "env", "python3", "curl", "jq", "perl",
        "mkdir", "chmod", "cat", "rm", "cp", "mv", "grep", "dirname", "basename", "pwd", "uname",
    )
    for cmd in needed:
        if cmd in omit:
            continue
        found = shutil.which(cmd)
        if found:
            (dest / cmd).symlink_to(found)


class InstallerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.xdg = self.root / "xdg"
        self.home.mkdir()
        self.xdg.mkdir()
        self.log_file = self.root / "herdr.log"
        self.state_file = self.root / "herdr-state.json"

    def write_fake_herdr(self, path: Path) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(FAKE_HERDR_SCRIPT, encoding="utf-8")
        path.chmod(0o755)

    def herdr_calls(self) -> list[list[str]]:
        if not self.log_file.exists():
            return []
        return [json.loads(line) for line in self.log_file.read_text(encoding="utf-8").splitlines()]

    def base_env(self, bin_dir: Path) -> dict[str, str]:
        return {
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.xdg),
            "XDG_DATA_HOME": str(self.xdg / "data"),
            "PATH": str(bin_dir),
            "FAKE_HERDR_LOG": str(self.log_file),
            "FAKE_HERDR_STATE": str(self.state_file),
        }

    def test_missing_prerequisite_fails_fast_without_installing_herdr(self):
        bin_dir = self.root / "bin"
        build_isolated_bin(bin_dir, omit=("jq",))
        marker = self.root / "installer-ran"
        env = self.base_env(bin_dir)
        env["HERDR_INSTALL_CMD"] = f"touch {marker}"

        done = subprocess.run(
            ["bash", str(INSTALLER)],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("jq", done.stderr)
        self.assertFalse(marker.exists(), "缺少依赖时不应执行 herdr 安装命令")

    def test_missing_herdr_runs_official_installer_and_uses_installed_binary(self):
        bin_dir = self.root / "bin"
        build_isolated_bin(bin_dir)
        fake_src = self.root / "fake-herdr-src"
        self.write_fake_herdr(fake_src)
        env = self.base_env(bin_dir)
        # 模拟官方安装器将 herdr 安装到 $HOME/.local/bin/herdr（且该目录不在 PATH 中）
        env["HERDR_INSTALL_CMD"] = (
            f'mkdir -p "$HOME/.local/bin" && cp "{fake_src}" "$HOME/.local/bin/herdr" && chmod 755 "$HOME/.local/bin/herdr"'
        )

        done = subprocess.run(
            ["bash", str(INSTALLER)],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(done.returncode, 0, done.stderr + done.stdout)
        self.assertTrue((self.home / ".local/bin/herdr").is_file())
        install_dir = self.xdg / "data/herdr-rail"
        calls = self.herdr_calls()
        self.assertIn(["plugin", "link", str(install_dir), "--enabled"], calls)
        self.assertTrue((install_dir / "herdr-plugin.toml").is_file())
        self.assertTrue((install_dir / "bin/rail.py").is_file())
        self.assertTrue((install_dir / "bin/polyglot-translate").is_file())
        self.assertEqual(stat.S_IMODE((install_dir / "bin/rail.py").stat().st_mode), 0o755)
        self.assertEqual(stat.S_IMODE((install_dir / "bin/polyglot-translate").stat().st_mode), 0o755)

    def test_piped_github_install_writes_keybindings_and_env_template_idempotently(self):
        bin_dir = self.root / "bin"
        build_isolated_bin(bin_dir)
        self.write_fake_herdr(bin_dir / "herdr")
        env = self.base_env(bin_dir)
        env["FAKE_HERDR_SERVER_RUNNING"] = "1"
        script_text = INSTALLER.read_text(encoding="utf-8")

        # 模拟 curl -fsSL ... | bash（通过 stdin 管道执行，无本地 herdr-plugin.toml）
        done = subprocess.run(
            ["bash", "-s"],
            input=script_text, env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(done.returncode, 0, done.stderr + done.stdout)
        calls = self.herdr_calls()
        self.assertIn(["plugin", "install", "LiuChen19960902/lightty/plugins/herdr-rail", "-y"], calls)
        self.assertIn(["server", "reload-config"], calls)

        config_path = self.xdg / "herdr/config.toml"
        self.assertTrue(config_path.is_file())
        cfg = config_path.read_text(encoding="utf-8")
        self.assertIn('key = "alt+e"', cfg)
        self.assertIn('key = "prefix+e"', cfg)
        self.assertEqual(cfg.count('command = "finecat.rail.toggle"'), 2)

        env_path = self.xdg / "polyglot-llm/.env"
        self.assertTrue(env_path.is_file())
        self.assertEqual(stat.S_IMODE(env_path.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(env_path.parent.stat().st_mode), 0o700)
        env_text = env_path.read_text(encoding="utf-8")
        self.assertIn('TRANSLATE_BASE_URL="https://api.finecat.life"', env_text)
        self.assertIn("TRANSLATE_API_KEY", env_text)
        self.assertIn("TRANSLATE_MODEL", env_text)

        # 写入用户自己的凭据与额外配置后重跑：不得覆盖凭据，也不得重复追加快捷键
        env_path.write_text("TRANSLATE_API_KEY=keep-my-secret\n", encoding="utf-8")
        config_path.write_text(cfg + "\n[terminal]\nkitty_graphics = false\n", encoding="utf-8")
        self.log_file.unlink()

        done2 = subprocess.run(
            ["bash", "-s"],
            input=script_text, env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(done2.returncode, 0, done2.stderr + done2.stdout)
        calls2 = self.herdr_calls()
        self.assertIn(["plugin", "uninstall", "finecat.rail"], calls2)
        self.assertIn(["plugin", "install", "LiuChen19960902/lightty/plugins/herdr-rail", "-y"], calls2)
        self.assertEqual(env_path.read_text(encoding="utf-8"), "TRANSLATE_API_KEY=keep-my-secret\n")
        cfg2 = config_path.read_text(encoding="utf-8")
        self.assertEqual(cfg2.count('command = "finecat.rail.toggle"'), 2)
        self.assertIn("kitty_graphics = false", cfg2)

    def test_local_relink_replaces_existing_local_plugin_and_supports_github_ref_and_no_keybindings(self):
        bin_dir = self.root / "bin"
        build_isolated_bin(bin_dir)
        self.write_fake_herdr(bin_dir / "herdr")
        # 模拟本机已有旧目录链接（如从 /old/herdr-rail 切换到仓内 plugins/herdr-rail）
        self.state_file.write_text(
            json.dumps({"plugins": {"finecat.rail": {"source": "local:/old/herdr-rail"}}}),
            encoding="utf-8",
        )
        env = self.base_env(bin_dir)

        done = subprocess.run(
            ["bash", str(INSTALLER), "--no-keybindings"],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(done.returncode, 0, done.stderr + done.stdout)
        calls = self.herdr_calls()
        install_dir = self.xdg / "data/herdr-rail"
        unlink_idx = calls.index(["plugin", "unlink", "finecat.rail"])
        link_idx = calls.index(["plugin", "link", str(install_dir), "--enabled"])
        self.assertLess(unlink_idx, link_idx)
        self.assertFalse((self.xdg / "herdr/config.toml").exists())

        # 显式传 --dev-link 时才直接链接源码仓库目录（用于开发调试）
        self.log_file.unlink()
        done_dev = subprocess.run(
            ["bash", str(INSTALLER), "--dev-link", "--no-keybindings"],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(done_dev.returncode, 0, done_dev.stderr + done_dev.stdout)
        calls_dev = self.herdr_calls()
        self.assertIn(["plugin", "unlink", "finecat.rail"], calls_dev)
        self.assertIn(["plugin", "link", str(PLUGIN_DIR), "--enabled"], calls_dev)

        # 本地目录内加 --github --ref 时走 GitHub 安装并带 --ref 参数
        self.log_file.unlink()
        done_gh = subprocess.run(
            ["bash", str(INSTALLER), "--github", "--ref", "v0.1.1", "--no-keybindings"],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(done_gh.returncode, 0, done_gh.stderr + done_gh.stdout)
        calls_gh = self.herdr_calls()
        self.assertIn(["plugin", "unlink", "finecat.rail"], calls_gh)
        self.assertIn(
            ["plugin", "install", "LiuChen19960902/lightty/plugins/herdr-rail", "--ref", "v0.1.1", "-y"],
            calls_gh,
        )

    def test_herdr_install_pipeline_failure_surfaces_upstream_error(self):
        bin_dir = self.root / "bin"
        build_isolated_bin(bin_dir)
        env = self.base_env(bin_dir)
        # 无 pipefail 时，右侧 sh 读到 EOF 会返回 0 从而吞掉左侧 curl 的错误退出码。
        env["HERDR_INSTALL_CMD"] = "sh -c 'echo simulated-curl-error >&2; exit 7' | sh"

        done = subprocess.run(
            ["bash", str(INSTALLER)],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("simulated-curl-error", done.stderr)
        self.assertNotIn("安装后仍未在 PATH", done.stderr)

    def test_invalid_dev_link_combinations_fail_before_removing_existing_plugin(self):
        bin_dir = self.root / "bin"
        build_isolated_bin(bin_dir)
        self.write_fake_herdr(bin_dir / "herdr")
        initial_state = {"plugins": {"finecat.rail": {"source": "local:/existing/rail"}}}
        self.state_file.write_text(json.dumps(initial_state), encoding="utf-8")
        env = self.base_env(bin_dir)

        bad_local = subprocess.run(
            ["bash", str(INSTALLER), "--github", "--dev-link"],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertNotEqual(bad_local.returncode, 0)
        self.assertEqual(json.loads(self.state_file.read_text(encoding="utf-8")), initial_state)
        self.assertFalse(any(c[:2] in (["plugin", "unlink"], ["plugin", "uninstall"]) for c in self.herdr_calls()))

        bad_piped = subprocess.run(
            ["bash", "-s", "--", "--dev-link"],
            input=INSTALLER.read_text(encoding="utf-8"),
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertNotEqual(bad_piped.returncode, 0)
        self.assertEqual(json.loads(self.state_file.read_text(encoding="utf-8")), initial_state)
        self.assertFalse(any(c[:2] in (["plugin", "unlink"], ["plugin", "uninstall"]) for c in self.herdr_calls()))


if __name__ == "__main__":
    unittest.main()

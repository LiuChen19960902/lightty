"""Run inside WSL2 via `uv run --no-project python` to verify the real Windows pipe."""

import json
import os
from pathlib import Path
import struct
import subprocess
import sys

MAGIC = b"WSLGW01\n"
HEADER = struct.Struct("<BBHII")
SYSTEM32 = Path("/mnt/c/Windows/System32")
DEFAULT_TARGET_DIR = Path.home() / ".cache/lightty-target"
HELPER = (
    Path(os.environ.get("CARGO_TARGET_DIR", DEFAULT_TARGET_DIR))
    / "x86_64-unknown-linux-musl/release/wsl-helper"
)


def request(pipe, req_id, **data):
    body = json.dumps(data).encode()
    pipe.write(HEADER.pack(1, 0, 0, req_id, len(body)) + body)
    pipe.flush()


def receive(pipe, req_id, expected_kind):
    kind, flags, reserved, actual_id, length = HEADER.unpack(pipe.read(12))
    assert (kind, reserved, actual_id) == (expected_kind, 0, req_id)
    assert length <= (65536 if kind == 3 else 262144)
    body = pipe.read(length)
    assert len(body) == length
    return flags, body


def main():
    distro = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("WSL_DISTRO_NAME")
    if not distro:
        raise SystemExit("Specify a target WSL distro via CLI argument or WSL_DISTRO_NAME")
    with subprocess.Popen(
        [SYSTEM32 / "wsl.exe", "-d", distro, "--exec", HELPER],
        cwd=SYSTEM32,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as child:
        try:
            assert child.stdout.read(8) == MAGIC
            child.stdin.write(MAGIC)
            child.stdin.flush()
            request(child.stdin, 1, op="get_env_info")
            flags, payload = receive(child.stdout, 1, 2)
            info = json.loads(payload)
            assert flags == 0 and info["result"] == "env_info"
            assert isinstance(info["uid"], int) and info["home"].startswith("/")
            default_root = info["default_root"]
            assert default_root.startswith("/")
            request(child.stdin, 2, op="list_dir", path=default_root, include_hidden=False)
            flags, payload = receive(child.stdout, 2, 2)
            listing = json.loads(payload)
            assert flags == 0 and listing["result"] == "dir_list"
            actual = {e["path"] for e in listing["entries"]}
            expected = {
                str(p) for p in Path(default_root).iterdir() if not p.name.startswith(".")
            }
            assert actual == expected
            child.stdin.close()
            assert child.wait(timeout=5) == 0
            print(
                f"WSLGW01 + GetEnvInfo ({distro})",
                info,
                f"ListDir {default_root}",
                len(actual),
                "entries, exit 0",
            )
        finally:
            if child.poll() is None:
                child.kill()


if __name__ == "__main__":
    main()

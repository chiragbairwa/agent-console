#!/usr/bin/env python3
"""Smoke-test the server inside a packaged executable without a desktop or Bun."""
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.error import URLError
from urllib.request import Request, urlopen


def check_server(binary):
    with tempfile.TemporaryDirectory(prefix="ac-package-") as directory:
        home = Path(directory)
        stub = home / "claude"
        stub.write_text('#!/bin/sh\ntouch "$AC_CONFIG_DIR/stub-ran"\nexec sleep 600\n')
        stub.chmod(0o755)
        (home / "config.json").write_text(json.dumps({
            "roots": [directory], "advisorCwd": directory, "advisorDigestMin": 0,
        }))
        tmux = home.name
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        env = dict(os.environ, HOME=directory, AC_CONFIG_DIR=directory, AC_PORT=str(port),
                   AC_TMUX_SOCKET=tmux, PATH=f"{directory}:{os.environ['PATH']}", SHELL="/bin/sh")
        for key in ("DISPLAY", "WAYLAND_DISPLAY", "AC_ID"):
            env.pop(key, None)

        def request(path, token):
            return urlopen(Request(f"http://127.0.0.1:{port}{path}",
                                   headers={"x-ac-token": token}), timeout=1)

        def stop(process):
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()

        token_file = home / "token"
        process = None
        with (home / "serve.log").open("wb") as log:
            try:
                before = None
                for _ in range(2):
                    process = subprocess.Popen([binary, "serve", "--no-open"], env=env,
                                               cwd=home, stdout=log, stderr=subprocess.STDOUT)
                    deadline = time.monotonic() + 15
                    while process.poll() is None and time.monotonic() < deadline:
                        try:
                            token = token_file.read_text().strip()
                            with request("/api/state", token) as reply:
                                workers = json.load(reply)["state"]["workers"]
                            if (home / "stub-ran").exists() and any(
                                worker["id"] == "advisor" for worker in workers
                            ):
                                break
                        except (OSError, URLError):
                            pass
                        time.sleep(0.1)
                    else:
                        raise RuntimeError("Packaged server did not start the fake advisor")
                    with request("/app", token) as reply:
                        assert b"<html" in reply.read().lower(), "Missing embedded web page"
                    assert before is None or token == before, "Token changed after restart"
                    before = token
                    stop(process)

                sessions = subprocess.check_output(
                    ["tmux", "-L", tmux, "ls", "-F", "#{session_name}"], env=env, text=True
                )
                assert sessions.splitlines().count("ac-advisor") == 1, sessions
            except Exception:
                print((home / "serve.log").read_text(), file=sys.stderr)
                raise
            finally:
                if process is not None:
                    stop(process)
                subprocess.run(["tmux", "-L", tmux, "kill-server"], env=env,
                               stderr=subprocess.DEVNULL, check=False)


if __name__ == "__main__":
    check_server(str(Path(sys.argv[1]).resolve()))

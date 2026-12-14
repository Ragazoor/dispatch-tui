"""Run with python3 tests/codex_queue.py (Codex CLI and pexpect required).

Exercise the real queue against a local Responses server. Holding the first
response open while queueing makes the busy case independent of timing.
"""

import json
import os
import subprocess
import tempfile
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import pexpect

FIRST = "waiting for plan confirmation"
REPLY = "[message from orchestrator atlas] go ahead"


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        inputs = [
            part.get("text")
            for item in request.get("input", [])
            if item.get("role") == "user"
            for part in item["content"]
        ]
        if inputs and inputs[-1] == FIRST and not self.server.queued:
            rollout, = Path(self.server.env["CODEX_HOME"]).glob("sessions/**/rollout-*.jsonl")
            with rollout.open() as stream:
                thread = json.loads(stream.readline())["payload"]["id"]
            subprocess.run(
                ["codex", "queue", "--thread", thread, "--message", REPLY],
                env=self.server.env, check=True, timeout=10,
            )
            self.server.queued = True
        elif inputs and inputs[-1] == REPLY and self.server.queued:
            self.server.received = True

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for event in [
            dict(type="response.created", response=dict(id="r")),
            dict(type="response.output_item.done", item=dict(
                type="message", id="m", role="assistant",
                content=[dict(type="output_text", text="done")],
            )),
            dict(type="response.completed", response=dict(id="r")),
        ]:
            self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())


def test_busy_queue():
    with tempfile.TemporaryDirectory() as home, HTTPServer(("127.0.0.1", 0), Model) as server:
        server.env = dict(HOME=home, CODEX_HOME=home, PATH=os.environ["PATH"], TERM="xterm-256color")
        server.queued = server.received = False
        Path(home, "config.toml").write_text(f'''model_provider="localtest"
model="gpt-5"
check_for_update_on_startup=false
[model_providers.localtest]
name="localtest"
base_url="http://127.0.0.1:{server.server_port}/v1"
wire_api="responses"
[projects.{json.dumps(os.getcwd())}]
trust_level="trusted"
''')
        cli = pexpect.spawn("codex", ["--no-daemon", "--no-alt-screen", FIRST],
                            env=server.env, dimensions=(42, 140))
        try:
            cli.send(b"\x1b[1;1R")  # Terminal cursor position report.
            deadline = time.monotonic() + 20
            while not server.received:
                server.timeout = deadline - time.monotonic()
                if server.timeout <= 0:
                    raise AssertionError(f"No reply in next user input (queued={server.queued})")
                server.handle_request()
        finally:
            cli.close(force=True)


if __name__ == "__main__":
    test_busy_queue()

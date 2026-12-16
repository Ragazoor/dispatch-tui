"""Run through the live_codex_session test (see docs/testing.md).

Exercise a real Codex session under plugin/hooks/scripts/codex-session against
a local Responses server, with the app server requests the board makes
(src/codex_server.rs). The first turn stays open until it is interrupted, so
no case depends on timing.
"""

import base64
import errno
import hashlib
import json
import os
import socket
import struct
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pexpect

SCRIPT = ".claude/plugins/local/dispatch/hooks/scripts/codex-session"
SESSION = "0194ed5b-f38a-71a7-93fe-7d246f201bae"
FIRST = "waiting for plan confirmation"
WAITING = "[message from orchestrator atlas] go ahead"
AFTER_INTERRUPT = "[message from orchestrator atlas] still there?"
RESUMED = "$dispatch:grill carry on"
PROBES = "probe the sandbox", "probe the sandbox after the resume"
MODEL = "gpt-6.3-astra"


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        inputs = [
            part.get("text")
            for item in request.get("input", [])
            if item.get("role") == "user"
            for part in item["content"]
        ]
        self.server.catalogues.extend(
            part["text"].split("### Available skills", 1)[1]
            for item in request.get("input", [])
            for part in item.get("content", [])
            if isinstance(part, dict) and "### Available skills" in part.get("text", "")
        )
        self.server.skills.extend(text for text in inputs if text.startswith("<skill>"))
        inputs = [text for text in inputs if not text.startswith("<skill>")]
        last = request["input"][-1]
        probing = inputs[-1] in PROBES
        if probing and last["type"] == "function_call_output":
            self.server.probed[inputs[-1]] = last["output"]
            probing = False
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.event(dict(type="response.created", response=dict(id="r")))
        self.server.seen.append(inputs[-1])
        if inputs[-1] in self.server.held:
            self.server.release.wait(60)
            return
        self.event(dict(type="response.output_item.done", item=dict(
            type="function_call", id="c", call_id=f"call-{len(self.server.seen)}",
            name="exec_command", arguments=json.dumps(dict(cmd=self.server.probe)),
        ) if probing else dict(
            type="message", id="m", role="assistant",
            content=[dict(type="output_text", text="done")],
        )))
        self.event(dict(type="response.completed", response=dict(id="r")))

    def event(self, event):
        self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())
        self.wfile.flush()


class Board:
    """The requests of src/codex_server.rs, over a minimal websocket."""

    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(10)
        self.sock.connect(path)
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall((
            "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n").encode())
        self.stream = self.sock.makefile("rb")
        assert b"101" in self.stream.readline()
        while self.stream.readline().strip():
            pass
        self.id = 0
        self.call("initialize", clientInfo=dict(name="dispatch", version="0"),
                  capabilities=dict(experimentalApi=True))
        self.write(dict(method="initialized"))

    def write(self, frame):
        data = json.dumps(frame).encode()
        self.sock.sendall(struct.pack("!BBH", 0x81, 0x80 | 126, len(data)) + bytes(4) + data)

    def call(self, method, **params):
        self.id += 1
        self.write(dict(id=self.id, method=method, params=params))
        while True:
            _, size = self.stream.read(2)
            if size == 126:
                size, = struct.unpack("!H", self.stream.read(2))
            elif size == 127:
                size, = struct.unpack("!Q", self.stream.read(8))
            answer = json.loads(self.stream.read(size))
            if answer.get("id") == self.id and "method" not in answer:
                return answer

    def is_active(self, thread):
        read = self.call("thread/read", threadId=thread)
        return read["result"]["thread"]["status"]["type"] == "active"

    def send(self, thread, text):
        added = self.call("thread/queue/add", threadId=thread, clientUserMessageId=text,
                          input=[dict(type="text", text=text)])
        assert "result" in added, added
        return self.call("thread/queue/start", threadId=thread)


def wait_for(what, done, seconds=30):
    deadline = time.monotonic() + seconds
    while not (result := done()):
        if time.monotonic() > deadline:
            raise AssertionError(f"timed out: {what}")
        time.sleep(0.05)
    return result


def pump(cli):
    while True:
        try:
            cli.read_nonblocking(65536, timeout=1)
        except pexpect.TIMEOUT:
            continue
        except (pexpect.EOF, OSError, ValueError):
            return


def interrupt(cli, rollout, times):
    def aborted():
        cli.send(b"\x1b")
        time.sleep(0.5)
        return rollout.read_text().count('"turn_aborted"') >= times
    wait_for("the interrupt", aborted)


def probe_command(home, port):
    connect = ("import socket,sys; s = socket.socket(socket.AF_UNIX); "
               "print(sys.argv[1], s.connect_ex(sys.argv[2]))")
    sockets = dict(tmux=f"{home}/tmux/default",
                   codex=f"{home}/.local/state/dispatch/codex/{SESSION}.sock",
                   own=f"{home}/own.sock")
    lines = [f"python3 -c '{connect}' {name} {path}" for name, path in sockets.items()]
    return "; ".join([
        *lines,
        f"tmux -S {sockets['tmux']} run-shell true || echo tmux refused",
        f"curl -s -o /dev/null -w 'http %{{http_code}}\\n' http://127.0.0.1:{port}/",
        "touch probe.tmp && rm probe.tmp && echo worktree written",
        "touch /usr/probe.tmp || echo outside refused",
    ])


def check_probe(board, server, thread, text):
    board.send(thread, text)
    wait_for(text, lambda: (board.call("thread/queue/start", threadId=thread),
                            text in server.probed)[1])
    lines = server.probed[text].splitlines()
    for expected in (f"tmux {errno.EACCES}", f"codex {errno.EACCES}", "own 0", "tmux refused",
                     "http 501", "worktree written", "outside refused"):
        assert expected in lines, (expected, lines)
    wait_for("an idle thread", lambda: not board.is_active(thread))


def test_messages(home, level):
    tmux = ["tmux", "-S", f"{home}/tmux/default", "-f", "/dev/null"]
    os.mkdir(f"{home}/tmux", 0o700)
    own = socket.socket(socket.AF_UNIX)
    own.bind(f"{home}/own.sock")
    own.listen()
    subprocess.run([*tmux, "new-session", "-d", "sleep 600"], check=True)
    try:
        run_messages(home, level)
        subprocess.run([*tmux, "list-sessions"], check=True, capture_output=True)
    finally:
        subprocess.run([*tmux, "kill-server"], check=False)


def run_messages(home, level):
    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        server.catalogues, server.skills = [], []
        server.daemon_threads = True
        server.probed, server.probe = {}, probe_command(home, server.server_port)
        server.seen, server.held, server.release = [], {FIRST, WAITING}, threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = dict(HOME=home, CODEX_HOME=home, PATH=os.environ["PATH"], TERM="xterm-256color",
                   DISPATCH_SESSION_ID=SESSION, TMUX=f"{home}/tmux/default,1,0")
        with Path(home, "config.toml").open("x") as config:
            config.write(f'''model_provider="localtest"
model="gpt-6.1-sol"
sandbox_mode="danger-full-access"
check_for_update_on_startup=false
[model_providers.localtest]
name="localtest"
base_url="http://127.0.0.1:{server.server_port}/v1"
wire_api="responses"
''')
        common = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
                                check=True, capture_output=True, text=True).stdout.strip()
        repo = json.dumps(os.path.dirname(common))
        trust = f'projects={{{repo}={{trust_level="trusted"}}}}'
        hook = Path(home, "hook.sh")
        hook.write_text(f"#!/bin/sh\ncat >> {home}/hooks; echo >> {home}/hooks\n")
        hook.chmod(0o755)
        handler = {"async": False, "command": str(hook), "timeout": 600, "type": "command"}
        digest = hashlib.sha256(json.dumps(
            {"event_name": "session_start", "hooks": [handler]},
            separators=(",", ":"), sort_keys=True).encode()).hexdigest()
        hooks = (f'hooks={{SessionStart=[{{hooks=[{{type="command",command="{hook}"}}]}}],'
                 f'state={{"/<session-flags>/config.toml:session_start:0:0"='
                 f'{{trusted_hash="sha256:{digest}"}}}}}}')
        flags = [*level, "-c", f'model="{MODEL}"', "-c", trust, "-c", hooks,
                 "-c", "plugins.dispatch@dispatch-local.enabled=true"]

        # A normal session in the very same directory must have no Dispatch skills.
        subprocess.run(["codex", "exec", "--ephemeral", "-m", MODEL, "hello"],
                       env=env, check=True, timeout=30, capture_output=True)
        assert server.catalogues and all("- dispatch:" not in c for c in server.catalogues)

        def window(*args):
            cli = pexpect.spawn(str(Path(home, SCRIPT)), ["codex", str(len(flags)), *flags, *args],
                                env=env, dimensions=(42, 140))
            cli.send(b"\x1b[1;1R")  # Terminal cursor position report.
            threading.Thread(target=pump, args=(cli,), daemon=True).start()
            return cli

        cli = window("-m", MODEL, "-c", trust, "--no-alt-screen", "--", FIRST)
        try:
            wait_for("the first turn", lambda: FIRST in server.seen)
            assert any("- dispatch:" in c for c in server.catalogues), server.catalogues
            rollout, = Path(home).glob("sessions/**/rollout-*.jsonl")
            with rollout.open() as stream:
                meta = json.loads(stream.readline())["payload"]
            # What src/dispatch/codex.rs::user_threads finds a session by.
            assert (meta["thread_source"], meta["cwd"]) == ("user", os.getcwd()), meta
            assert "subagent" not in meta["source"], meta
            thread = meta["id"]
            board = Board(f"{home}/.local/state/dispatch/codex/{SESSION}.sock")

            listed = board.call("skills/list", cwds=[os.getcwd()], forceReload=True)
            skills = listed["result"]["data"][0]["skills"]
            assert any(s["name"] == "dispatch:grill" and s["enabled"] for s in skills)
            refused = board.send(thread, WAITING)
            assert "active" in refused["error"]["message"], refused
            assert board.is_active(thread)
            # AgentReadsWaitingMessagesBeforeClosing reads this field after a board restart.
            queued, = board.call("thread/queue/list", threadId=thread)["result"]["data"]
            part, = queued["input"]
            assert (part["type"], part["text"]) == ("text", WAITING), queued
            interrupt(cli, rollout, 1)
            wait_for("the waiting message", lambda: (
                board.call("thread/queue/start", threadId=thread), WAITING in server.seen)[1])

            interrupt(cli, rollout, 2)
            wait_for("an idle thread", lambda: not board.is_active(thread))
            assert "result" in board.send(thread, AFTER_INTERRUPT)
            wait_for("the message after the interrupt", lambda: AFTER_INTERRUPT in server.seen)
            assert board.call("thread/queue/list", threadId=thread)["result"]["data"] == []

            check_probe(board, server, thread, PROBES[0])

            cli.close(force=True)
            cli = window("resume", thread, "-m", MODEL, "-c", trust, "--no-alt-screen", "--", RESUMED)
            wait_for("the resumed turn", lambda: RESUMED in server.seen)
            skill = Path(home, "plugins/cache/dispatch-local/dispatch/local/skills/grill/SKILL.md")
            assert any("<name>dispatch:grill</name>" in body and
                       skill.read_text().strip() in body for body in server.skills)
            check_probe(Board(f"{home}/.local/state/dispatch/codex/{SESSION}.sock"),
                        server, thread, PROBES[1])
            with rollout.open() as stream:
                contexts = [e["payload"] for e in map(json.loads, stream)
                            if e["type"] == "turn_context"]
            for context in contexts:
                assert context["model"] == MODEL, context
                assert context["approval_policy"] == "on-request", context
                assert context["approvals_reviewer"] == "auto_review", context
                assert context["active_permission_profile"]["id"] == "dispatch", context
            starts = [json.loads(line) for line in Path(home, "hooks").read_text().splitlines()
                      if line.strip()]
            assert [s["source"] for s in starts] == ["startup", "resume"], starts
            assert {s["session_id"] for s in starts} == {thread}, starts
        finally:
            server.release.set()
            cli.close(force=True)


if __name__ == "__main__":
    test_messages(sys.argv[1], json.loads(sys.argv[2]))

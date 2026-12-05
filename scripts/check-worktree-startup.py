#!/usr/bin/env python3
"""Check real CLI startup through agentd in fresh linked worktrees (Linux/WSL).

No user prompt is sent. Every child gets an empty home, synthetic state and
explicit CLI paths. Grok uses a fake API key and loopback catalog/key-check
endpoints; the server refuses all model requests, including native background
queries during startup. Nothing uses the user's
accounts or saved trust grants. Run after building agentd; see DEVELOPMENT.md.
"""

import argparse
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import threading
import time


class Catalog(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.server.requests.append(["GET", self.path])
        if self.path == "/v1/models":
            body = {"object": "list", "data": [{"id": "grok-fixture", "object": "model"}]}
        elif self.path == "/v1/api-key":
            body = {"api_key_id": "fixture", "api_key_blocked": False}
        else:
            self.send_error(404)
            return
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        self.server.requests.append(["POST", self.path])
        self.send_error(403, "Model requests are forbidden by this startup probe")


class Service:
    def __init__(self, binary, cwd, env, stderr):
        self.process = subprocess.Popen(
            [str(binary), "--stdio"], cwd=cwd, env=env, text=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr,
        )
        self.condition = threading.Condition()
        self.responses = {}
        self.requests = []
        self.serial = 0
        self.finished = False
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        try:
            for line in self.process.stdout:
                frame = json.loads(line)
                with self.condition:
                    if "id" in frame:
                        if "method" in frame:
                            # Record and refuse unexpected interaction, including trust.
                            self.requests.append(frame)
                            self.send({"jsonrpc": "2.0", "id": frame["id"], "error": {
                                "code": -32601, "message": "No interactive approval in this probe"}})
                        else:
                            self.responses[frame["id"]] = frame
                    self.condition.notify_all()
        finally:
            with self.condition:
                self.finished = True
                self.condition.notify_all()

    def send(self, frame):
        self.process.stdin.write(json.dumps(frame) + "\n")
        self.process.stdin.flush()

    def call(self, method, params, seconds=45):
        with self.condition:
            self.serial += 1
            serial = self.serial
            self.send({"jsonrpc": "2.0", "id": serial, "method": method, "params": params})
            self.condition.wait_for(lambda: serial in self.responses or self.finished, seconds)
            response = self.responses.pop(serial, None)
        if response is None or "error" in response:
            raise RuntimeError(f"{method} failed: {response}; unexpected requests: {self.requests}")
        return response["result"]

    def close(self):
        try:
            self.call("agentd.shutdown", {}, seconds=5)
        finally:
            self.process.stdin.close()
            try:
                self.process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)
            self.reader.join(timeout=5)
            self.process.stdout.close()


def executable(value):
    path = shutil.which(value)
    if path is None:
        raise ValueError(f"Executable not found: {value}")
    return Path(path).absolute()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agentd", required=True)
    parser.add_argument("--output", type=Path, required=True, help="New evidence directory outside the repository")
    for agent in ["claude", "codex", "grok"]:
        parser.add_argument("--" + agent, default=agent, help="Installed CLI executable")
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("Run in Linux/WSL, where the desktop hosts these CLIs")
    binaries = {name: executable(getattr(args, name)) for name in ["agentd", "claude", "codex", "grok"]}
    root = args.output.absolute()
    root.mkdir(parents=True, exist_ok=False)
    home_dir, repository, host_dir = [root / part for part in ["home", "repository", "host"]]
    for path in [home_dir, repository, host_dir]:
        path.mkdir()
    # The shared host's cwd is outside the worktrees, as it can be in production.
    env = {"HOME": str(home_dir), "PATH": str(executable("node").parent) + ":/usr/bin:/bin",
           "LANG": "C.UTF-8", "TERM": "dumb", "GIT_CONFIG_NOSYSTEM": "1",
           "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
           "SYNCHORD_STATE_DIR": str(root / "state"), "SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS": "40000",
           "SYNCHORD_MUSE_PATH": str(root / "missing-muse"),
           "SYNCHORD_ANTIGRAVITY_SERVER_PATH": str(root / "missing-antigravity-server")}
    env.update({"SYNCHORD_" + name.upper() + "_PATH": str(binaries[name]) for name in ["claude", "codex", "grok"]})

    def git(*arguments):
        return subprocess.check_output(
            ["git", "-c", "user.name=Startup fixture", "-c", "user.email=fixture@example.invalid",
             "-C", str(repository), *arguments], env=env, stderr=subprocess.STDOUT, timeout=15,
        ).decode().strip()

    git("init", "--quiet", "--initial-branch=main")
    (repository / "AGENTS.md").write_text("Synthetic worktree startup fixture.\n")
    (repository / "src").mkdir()
    (repository / "src/module.txt").write_text("Synthetic source.\n")
    git("add", ".")
    git("commit", "--quiet", "-m", "Startup fixture")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Catalog)
    server.requests = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    endpoint = f"http://127.0.0.1:{server.server_port}/v1"
    env.update({"XAI_API_KEY": "xai-fixture-not-a-key", "GROK_MODELS_BASE_URL": endpoint,
                "GROK_XAI_API_BASE_URL": endpoint, "GROK_FOLDER_TRUST": "1"})
    results = {"versions": {}, "cases": [], "unexpectedRequests": [], "http": server.requests}
    service = None
    try:
        for agent in ["claude", "codex", "grok"]:
            results["versions"][agent] = subprocess.check_output(
                [str(binaries[agent]), "--version"], env=env, cwd=host_dir, timeout=15,
                stderr=subprocess.STDOUT, text=True,
            ).strip()
        with (root / "agentd-stderr.log").open("w") as stderr:
            service = Service(binaries["agentd"], host_dir, env, stderr)
            try:
                for agent, mode in [
                    ("claude", "default"), ("claude", "bypassPermissions"),
                    ("codex", "read-only"), ("codex", "agent-full-access"),
                    ("grok", "default"), ("grok", "always-approve"),
                    ("grok", "always-approve-sandboxed"),
                ]:
                    case = {"agent": agent, "permissionMode": mode, "sessions": []}
                    results["cases"].append(case)
                    for index in range(2):
                        worktree = root / "team-worktrees" / f"{agent}-{mode}-{index}"
                        git("worktree", "add", "--quiet", "--detach", str(worktree), "HEAD")
                        params = {"agent": agent, "workspacePath": str(worktree / "src"),
                                  "permissionMode": mode, "transport": "acp" if agent == "grok" else "native"}
                        if agent == "claude":
                            params["model"] = "haiku"  # This catalog exposes no effort for Haiku.
                        elif agent == "codex":
                            params.update(model="gpt-5.6-luna", reasoningEffort="low")
                        started = time.monotonic()
                        snapshot = service.call("session.create", params)["snapshot"]
                        choices = {option["id"]: option["currentValue"] for option in snapshot["configOptions"]}
                        assert choices["permission_mode"] == mode, choices
                        assert snapshot["workspacePath"] == params["workspacePath"], snapshot
                        assert snapshot["runtime"] == "ready", snapshot
                        assert not snapshot["turns"], "Startup must not create a model turn"
                        case["sessions"].append({"id": snapshot["sessionId"], "cwd": snapshot["workspacePath"],
                                                  "seconds": round(time.monotonic() - started, 3)})
                    assert case["sessions"][0]["id"] != case["sessions"][1]["id"]
                    print(json.dumps(case), flush=True)
                    for session in case["sessions"]:
                        service.call("session.close", {"sessionId": session["id"]})
                assert not service.requests, service.requests
                results["passed"] = True
            finally:
                service.close()
    except Exception as error:
        results["error"] = str(error)
        raise
    finally:
        if service:
            results["unexpectedRequests"] = service.requests
        server.shutdown()
        server.server_close()
        results["refusedModelRequests"] = sum(method == "POST" for method, _ in server.requests)
        (root / "result.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"Startup passed; evidence: {root}")


if __name__ == "__main__":
    main()

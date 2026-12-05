#!/usr/bin/env python3
"""A stand-in for the `codex` npm launcher and the native app-server it starts.

Codex's launcher is Node: it spawns the native binary with inherited stdio,
waits for it and forwards only the signals it can catch. Killing the launcher
alone leaves the native process running, reparented and holding its pipes.
This launcher does the same. The native process is `codex-native` beside this
file when that exists (a simulator fixture), otherwise the small app-server
below, which answers what discovery, the allowance read and the history
listing ask and then reads until its input ends, as the real one does. Each
native process id is appended to `native.pids` beside this file. No
credentials, network or model.
"""
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))

if os.environ.get("CODEX_LAUNCHER_ROLE") != "native":
    simulator = os.path.join(HERE, "codex-native")
    native = [simulator] if os.path.exists(simulator) else [sys.executable, os.path.abspath(__file__)]
    child = subprocess.Popen(native + sys.argv[1:], env=dict(os.environ, CODEX_LAUNCHER_ROLE="native"))
    with open(os.path.join(HERE, "native.pids"), "a") as pids:
        pids.write(f"{child.pid}\n")
    sys.exit(child.wait())

if "--version" in sys.argv[1:]:
    print("codex-cli 0.155.1-fixture")
    sys.exit(0)

RESULTS = {
    "initialize": {"userAgent": "codex-launcher-fixture"},
    "model/list": {
        "data": [
            {
                "model": "gpt-fixture",
                "displayName": "GPT Fixture",
                "isDefault": True,
                "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "high"}],
                "defaultReasoningEffort": "low",
            }
        ]
    },
    "account/rateLimits/read": {
        "rateLimits": {"primary": {"usedPercent": 25, "windowDurationMins": 300}}
    },
    "thread/list": {"data": [], "nextCursor": None},
}

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message or "method" not in message:
        continue
    result = RESULTS.get(message["method"], {})
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}) + "\n")
    sys.stdout.flush()

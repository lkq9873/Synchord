#!/usr/bin/python3
"""Local app-server protocol fixture. Never loads a vendor account or model."""
import json
import os
from pathlib import Path
import sys
import threading
import time

if "--version" in sys.argv:
    print("codex-cli 0.153.4")
    sys.exit(0)

root = Path(os.environ["HOME"])
thread_id = "fixture-native-thread"
turn_id = "fixture-native-turn"
lock = threading.Lock()


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})


def notify(method, **params):
    send({"jsonrpc": "2.0", "method": method, "params": {"threadId": thread_id, "turnId": turn_id, **params}})


def work():
    item = {"type": "commandExecution", "id": "fixture-command", "command": "cargo test", "cwd": str(root), "status": "inProgress", "commandActions": [{"type": "unknown", "command": "cargo test"}]}
    notify("item/started", item=item)
    notify("item/commandExecution/outputDelta", itemId=item["id"], delta="BEGIN\n")
    notify("item/commandExecution/outputDelta", itemId=item["id"], delta="Checking 日志 🌱\n")
    notify("item/commandExecution/outputDelta", threadId="wrong-thread", itemId=item["id"], delta="MUST NOT SHOW WRONG THREAD")
    notify("item/commandExecution/outputDelta", turnId="wrong-turn", itemId=item["id"], delta="MUST NOT SHOW WRONG TURN")
    # Hold the final result until the test has observed a live output event.
    for _ in range(1200):
        if (root / "release-command").exists():
            break
        time.sleep(.05)
    else:
        return
    if os.environ.get("FIXTURE_COMMAND_EXIT") == "1":
        notify("item/commandExecution/outputDelta", itemId=item["id"], delta="LAST BEFORE EXIT\n")
        os._exit(7)
    notify("item/completed", item={**item, "status": "completed", "aggregatedOutput": "BEGIN\nFINAL authoritative output\n", "exitCode": 0, "durationMs": 900})
    notify("item/commandExecution/outputDelta", itemId=item["id"], delta="MUST NOT SHOW LATE OUTPUT")
    notify("turn/completed", turn={"id": turn_id, "status": "completed"})


for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if method == "initialize":
        reply(request, {"userAgent": "Synchord local command fixture"})
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture (no model call)", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method in ("thread/start", "thread/resume"):
        reply(request, {"thread": {"id": thread_id}})
    elif method == "turn/start":
        reply(request, {"turn": {"id": turn_id}})
        threading.Thread(target=work, daemon=True).start()
    elif method == "turn/interrupt":
        notify("item/commandExecution/outputDelta", itemId="fixture-command", delta="LAST BEFORE STOP\n")
        reply(request, {})
        notify("turn/completed", turn={"id": turn_id, "status": "interrupted"})
    elif "id" in request:
        reply(request, {})

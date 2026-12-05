#!/usr/bin/python3
"""Local deterministic app-server peer. No account, model or child command."""
import json
import os
from pathlib import Path
import sys
import threading
import time

if "--version" in sys.argv:
    print("codex-cli 0.155.1")
    sys.exit(0)

root = Path(os.environ["HOME"])
case = os.environ.get("FIXTURE_TASK_CASE", "lifecycle")
thread_id = "local-task-thread"
send_lock = threading.Lock()
state_lock = threading.RLock()
items = {}
turn_number = 0


def send(value):
    with send_lock:
        print(json.dumps(value), flush=True)


def reply(request, result):
    send({"id": request["id"], "result": result})


def notify(method, turn="turn-1", **params):
    send({"method": method, "params": {"threadId": thread_id, "turnId": turn, **params}})


def command(item_id, process_id):
    return {"type": "commandExecution", "id": item_id, "processId": process_id,
            "command": "local fixture " + item_id, "cwd": str(root), "status": "inProgress"}


def finish(item_id, failed=False):
    with state_lock:
        item = items.pop(item_id, None)
        if item:
            notify("item/completed", item={**item, "status": "failed" if failed else "completed",
                   "aggregatedOutput": "LAST OUTPUT", "exitCode": -1 if failed else 0, "durationMs": 1234})


def watch():
    for _ in range(1200):
        if (root / "finish-first").exists():
            notify("item/commandExecution/outputDelta", itemId="cmd-1", delta="LATE OUTPUT")
            notify("item/commandExecution/outputDelta", turn="foreign-turn", itemId="cmd-1", delta="MUST NOT SHOW")
            notify("item/completed", turn="foreign-turn", item={**command("cmd-1", "7"), "status": "failed", "aggregatedOutput": "MUST NOT SHOW"})
            # Leave a flush interval so the incremental output is independently tested.
            time.sleep(.3)
            finish("cmd-1")
            if turn_number > 1:
                send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": "turn-1", "status": "completed"}}})
            return
        time.sleep(.02)


for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if "id" not in request:
        continue
    with (root / "native-requests.jsonl").open("a") as log:
        log.write(json.dumps(request) + "\n")
    params = request.get("params", {})
    if method == "initialize":
        reply(request, {})
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method in ("thread/start", "thread/resume"):
        reply(request, {"thread": {"id": thread_id}})
    elif method == "turn/start":
        turn_number += 1
        native = "turn-" + str(turn_number)
        reply(request, {"turn": {"id": native}})
        send({"method": "turn/started", "params": {"threadId": thread_id, "turn": {"id": native}}})
        if turn_number == 1:
            with state_lock:
                items["cmd-1"] = command("cmd-1", "7")
                items["listed-only"] = command("listed-only", "8")
                notify("item/started", item=items["cmd-1"])
            send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": native, "status": "completed"}}})
            threading.Thread(target=watch, daemon=True).start()
    elif method == "thread/backgroundTerminals/list":
        if case == "timeout":
            continue
        if case == "bad-page" and params.get("cursor"):
            reply(request, {"data": [{"itemId": "missing-fields"}]})
        elif case == "unsupported":
            send({"id": request["id"], "error": {"code": -32601, "message": "background terminals unavailable"}})
        elif (root / "broken-list").exists():
            reply(request, {"data": [{"itemId": "missing-fields"}]})
        else:
            with state_lock:
                rows = [{"itemId": item["id"], "processId": item["processId"], "command": item["command"], "cwd": item["cwd"]} for item in items.values()]
            offset = int(params.get("cursor") or "0")
            reply(request, {"data": rows[offset:offset+1], "nextCursor": str(offset+1) if offset+1 < len(rows) else None})
    elif method == "thread/backgroundTerminals/terminate":
        with state_lock:
            selected = next((item["id"] for item in items.values() if item["processId"] == params["processId"]), None)
        reply(request, {"terminated": bool(selected) and case != "stop-false"})
        if selected and case != "stop-false":
            finish(selected, True)
    elif method == "thread/backgroundTerminals/clean":
        # Every terminal stopped, as `/stop` asks.
        reply(request, {})
        for item_id in list(items):
            finish(item_id, True)
    elif method == "turn/interrupt":
        reply(request, {})
        send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": "turn-" + str(turn_number), "status": "interrupted"}}})
    else:
        reply(request, {})

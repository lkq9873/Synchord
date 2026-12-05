#!/usr/bin/python3
"""Local Codex callback fixture. Never reads credentials or calls a model."""
import json
import os
from pathlib import Path
import sys

if "--version" in sys.argv:
    print("codex-cli 0.153.4")
    sys.exit(0)

root = Path(os.environ["HOME"])
thread_id = "browser-native-thread"
# Several conversations may share one app-server, each thread with its own id.
started = 0
turn_id = "browser-native-turn"
pending = {}
results = []
operations = []
current = 0
scenario = ""
active = False
# The desktop tool the scenario calls: the browser, or other apps' windows.
tool = "synchord_browser"


def send(value):
    print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def notify(method, **params):
    send({"jsonrpc": "2.0", "method": method, "params": {"threadId": thread_id, "turnId": turn_id, **params}})


def child_metadata():
    return {"id": thread_id + "-child", "parentThreadId": thread_id,
            "source": {"subAgent": {"thread_spawn": {
                "parent_thread_id": thread_id, "agent_path": "/root/browser"}}}
            if scenario != "child-fork" else "cli",
            "status": {"type": "active"}}


def next_call():
    global current, active
    if current >= len(operations):
        active = False
        if scenario.startswith("child-"):
            notify("turn/completed", threadId=thread_id + "-child",
                   turn={"id": "browser-child-turn", "status": "completed"})
        notify("turn/completed", turn={"id": turn_id, "status": "completed"})
        return
    operation = operations[current]
    call_id = "browser-call-" + str(current)
    if scenario == "child-reused":
        call_id = "same-call-id"
    child = scenario.startswith("child-") and not (scenario == "child-reused" and current == 1)
    caller = thread_id + "-child" if child else thread_id
    caller_turn = "browser-child-turn" if child else turn_id
    request_id = 700 + current
    pending[request_id] = (call_id, operation, caller, caller_turn)
    notify("item/started", threadId=caller, turnId=caller_turn,
           item={"id": call_id, "type": "dynamicToolCall", "tool": tool, "arguments": operation, "status": "inProgress"})
    params = {"threadId": caller, "turnId": caller_turn, "callId": call_id, "tool": tool, "arguments": operation}
    if scenario == "foreign":
        params["threadId"] = "another-thread"
    if scenario in ("foreign-turn", "child-foreign-turn"):
        params["turnId"] = "another-turn"
    send({"jsonrpc": "2.0", "id": request_id, "method": "item/tool/call", "params": params})
    if scenario in ("duplicate", "child-duplicate"):
        send({"jsonrpc": "2.0", "id": 900, "method": "item/tool/call", "params": params})


for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get("method")
    params = frame.get("params", {})
    if method == "initialize":
        reply(frame, {"userAgent": "local-browser-fixture"})
    elif method == "model/list":
        reply(frame, {"data": [{"id": "fixture", "model": "fixture", "displayName": "Fixture", "isDefault": True, "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}], "inputModalities": ["text", "image"]}]})
    elif method in ("thread/start", "thread/resume"):
        if params.get("ephemeral") and params.get("threadSource") == "thread_title":
            # This fixture models browser ownership, not title inference. An
            # unsupported ephemeral request must not overwrite the live root.
            send({"id": frame["id"], "error": {"code": -32601,
                  "message": "Synthetic title generation is unavailable"}})
            continue
        (root / "browser-start.json").write_text(json.dumps({"method": method, "params": params}))
        if method == "thread/resume":
            thread = params.get("threadId", "browser-native-thread")
        else:
            started += 1
            thread = "browser-native-thread" if started == 1 else f"browser-native-thread-{started}"
        reply(frame, {"thread": {"id": thread}, "model": "fixture", "reasoningEffort": "low"})
    elif method == "turn/start":
        thread_id = params.get("threadId", thread_id)
        scenario = params["input"][0]["text"]
        current = 0
        active = True
        operations = [{"action": "open", "url": os.environ.get("SYNCHORD_BROWSER_FIXTURE_URL", "http://127.0.0.1:1425/")}]
        if scenario == "child-reused":
            operations += [{"action": "inspect"}]
        tool = "synchord_browser"
        if scenario == "workflow":
            operations += [{"action": "inspect"}, {"action": "click", "reference": "5:0"}, {"action": "type", "reference": "5:1", "text": "hello browser"}, {"action": "screenshot"}]
        if scenario.startswith("windows"):
            tool = "synchord_windows"
            operations = [{"action": "list"}]
            if scenario == "windows-workflow":
                # A model that passes the window with a click as well.
                operations += [{"action": "inspect", "window": "4654932"}, {"action": "click", "reference": "1:3", "window": "4654932"}, {"action": "type", "reference": "1:1", "text": "hello 你好"}, {"action": "screenshot", "window": "4654932"}]
        reply(frame, {"turn": {"id": turn_id}})
        notify("turn/started", turn={"id": turn_id})
        if scenario.startswith("child-"):
            notify("thread/started", thread=child_metadata())
            child_turn = {"id": "browser-child-turn", "rootTurnId": turn_id}
            if scenario == "child-old-root":
                child_turn["rootTurnId"] = "previous-parent-turn"
            elif scenario == "child-no-root":
                del child_turn["rootTurnId"]
            notify("turn/started", threadId=thread_id + "-child", turn=child_turn)
        next_call()
    elif method == "thread/read":
        reply(frame, {"thread": child_metadata()})
    elif method == "turn/steer":
        text = params["input"][0]["text"]
        finished = "older-child-turn" if text == "stale-child-completion" else "browser-child-turn"
        notify("turn/completed", threadId=thread_id + "-child",
               turn={"id": finished, "status": "completed"})
        reply(frame, {"turnId": turn_id})
    elif method == "turn/interrupt":
        reply(frame, {})
    elif method == "thread/unsubscribe":
        reply(frame, {})
    elif method:
        if "id" in frame:
            reply(frame, {})
    elif "id" in frame:
        result = frame.get("result", {"success": False, "error": frame.get("error")})
        results.append({"id": frame["id"], "result": result})
        (root / "browser-results.json").write_text(json.dumps(results))
        if frame["id"] not in pending:
            continue
        call_id, operation, caller, caller_turn = pending.pop(frame["id"])
        notify("item/completed", threadId=caller, turnId=caller_turn,
               item={"id": call_id, "type": "dynamicToolCall", "tool": tool, "arguments": operation, "status": "completed" if result.get("success") else "failed", "success": result.get("success", False), "contentItems": result.get("contentItems", [])})
        if operation["action"] == "inspect" and result.get("success"):
            try:
                snapshot = json.loads(result["contentItems"][0]["text"])
                button = next(e for e in snapshot["elements"] if e.get("name") == "Apply change")
                field = next(e for e in snapshot["elements"] if e.get("editable") and e.get("name") == "Note")
                operations[2]["reference"] = button["ref"]
                operations[3]["reference"] = field["ref"]
            except (KeyError, StopIteration, ValueError):
                pass
        current += 1
        next_call()

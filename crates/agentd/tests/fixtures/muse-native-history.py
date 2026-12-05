#!/usr/bin/python3
"""Isolated MSP catalog fixture. Unexpected mutating methods are errors."""
import json
import os
import re
from pathlib import Path
import sys

root = Path(os.environ["HOME"])
scenario = os.environ.get("HISTORY_SCENARIO", "inline")
if "--version" in sys.argv:
    print("1.3.0-fixture")
    sys.exit(0)
assert sys.argv[1:] == ["serve"]
assert os.environ["MUSE_NO_AUTO_UPDATE"] == "1"
with (root / "reader-pids").open("a") as output:
    output.write(str(os.getpid()) + "\n")


def send(value):
    print(json.dumps(value), flush=True)


def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})


def metadata(native="original-native-id"):
    return {"sessionId": native, "status": "idle", "turnCount": 1,
            "createdAt": "2026-09-01T00:00:00Z", "updatedAt": "2026-09-22T00:00:00Z",
            "path": str(root / "native"), "activeTurnId": "foreign-turn" if scenario == "busy" else None,
            "forkedFrom": None, "modelId": "fixture-model", "providerId": "fixture",
            "workspaceRoot": str(root), "name": "A CLI conversation", "approvalMode": {"mode": "allowAll"}}


items = [
    {"itemId": "user", "turnId": "native-turn", "revision": 1, "kind": "userMessage", "status": "completed", "text": "Original question"},
    {"itemId": "answer", "turnId": "native-turn", "revision": 2, "kind": "agentMessage", "status": "completed", "text": "Original answer"},
    {"itemId": "tool", "turnId": "native-turn", "revision": 1, "kind": "toolCall", "status": "completed", "tool": "Read", "args": "fixture input", "visibleOutput": "Recorded output"},
]
if scenario == "long":
    items = []
    for i in range(3000):
        items.append({"itemId": "user-" + str(i), "turnId": "native-turn-" + str(i), "revision": 1, "kind": "userMessage", "status": "completed", "text": "question-" + str(i)})
        items.append({"itemId": "answer-" + str(i), "turnId": "native-turn-" + str(i), "revision": 1, "kind": "agentMessage", "status": "completed", "text": "answer-" + str(i)})

for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    params = request.get("params", {})
    with (root / "calls.jsonl").open("a") as output:
        output.write(json.dumps({"method": method, "params": params}) + "\n")
    if method == "initialize":
        # Installed MSP ClientInfo.name schema; hyphens are invalid.
        assert re.fullmatch(r"[a-z0-9_]+", params["clientInfo"]["name"])
        reply(request, {"schema": {"version": 1}, "serverInfo": {"version": "1.3.0-fixture"}})
    elif method == "initialized":
        pass
    elif method == "session/list":
        assert params.get("limit") == 100
        if scenario == "search-many":
            assert params.get("cursor") is None
            sessions = []
            for i in range(120):
                meta = metadata(f"search-{i:03d}")
                if i == 5:
                    meta["name"] = "中文标题测试 Garden"
                elif i % 2 == 0:
                    meta["name"] = f"Garden log {i}"
                else:
                    meta["name"] = f"Garden notes {i}"
                sessions.append(meta)
            reply(request, {"sessions": sessions, "nextCursor": None})
        else:
            cursor = params.get("cursor")
            assert cursor in (None, "opaque:next")
            reply(request, {"sessions": [metadata("original-native-id" if cursor is None else "second-native-id")], "nextCursor": "opaque:next" if cursor is None else None})
    elif method == "session/read":
        assert params == {"sessionId": "original-native-id", "excludeItems": False}
        history = {"mode": "inline", "items": items, "snapshot": None}
        if scenario in ("paged", "loop", "empty"):
            history = {"mode": "none", "items": None, "snapshot": None, "noneReason": "budget"}
        if scenario == "snapshot":
            history = {"mode": "snapshot", "items": None, "snapshot": {"schemaVersion": 1, "state": {"items": items}, "viewCursor": "head"}}
        session = metadata("wrong-native-id" if scenario == "wrong-read" else "original-native-id")
        pending = [{"approvalId": "owned-elsewhere"}] if scenario == "pending" else []
        reply(request, {"session": session, "history": history, "pendingRequests": pending, "viewCursor": "head"})
    elif method == "view/page":
        assert params["sessionId"] == "original-native-id"
        assert params["direction"] == "backward" and "anchor" not in params
        cursor = params.get("cursor")
        source = {"first": {"id": "record", "sequence": 1}, "last": {"id": "record", "sequence": 1}, "stream": {"id": "original-native-id", "kind": "session"}}
        def event(name, cursor, **extra):
            return {"method": name, "params": {"sessionId": "original-native-id", "viewCursor": cursor, "sourceRange": source, **extra}}
        if scenario == "empty":
            reply(request, {"events": [], "nextCursor": None})
        elif scenario == "loop":
            reply(request, {"events": [event("item/completed", "item-user", item=items[0])], "nextCursor": "opaque:page"})
        elif cursor is None:
            reply(request, {"events": [event("item/completed", "item-answer", item=items[1]), event("turn/completed", "head", turnId="native-turn", terminal="completed"), event("item/completed", "after-head", item={**items[1], "revision": 3, "text": "Beyond the read boundary"})], "nextCursor": "opaque:page"})
        else:
            assert cursor == "opaque:page"
            reply(request, {"events": [event("item/completed", "item-user", item=items[0])], "nextCursor": None})
    elif method == "session/resume":
        assert params["sessionId"] == "original-native-id"
        reply(request, {"session": metadata("wrong-native-id" if scenario == "wrong-resume" else "original-native-id"), "history": {"mode": "inline", "items": items, "snapshot": None}, "pendingRequests": [], "viewCursor": "head"})
    elif method == "session/setApprovalMode":
        assert params["sessionId"] == "original-native-id" and params["mode"] == "promptUnmatched"
        reply(request, {"effectiveMode": {"mode": params["mode"]}})
    elif method == "model/list":
        reply(request, {"models": [{"modelId": "fixture-model"}]})
    elif method == "turn/start":
        assert params["sessionId"] == "original-native-id"
        reply(request, {"turnId": params["commandId"], "status": "accepted", "disposition": "started"})
        send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"sessionId": "original-native-id", "turnId": params["commandId"], "terminal": "completed"}})
    elif "id" in request:
        send({"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32601, "message": "Unexpected fixture method: " + str(method)}})

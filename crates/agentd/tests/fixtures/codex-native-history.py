#!/usr/bin/python3
"""Synthetic app-server. Catalog reads may not load or mutate a thread."""
import json
import os
from pathlib import Path
import sys

root = Path(os.environ["HOME"])
scenario = os.environ.get("HISTORY_SCENARIO", "inline")
if "--version" in sys.argv:
    print("codex-cli 0.160.0-fixture")
    sys.exit(0)
assert sys.argv[1:] == ["app-server", "--stdio"]
read_count = 0
approval = "untrusted"
sandbox = {"type": "workspaceWrite", "writableRoots": [str(root / "original-extra")], "networkAccess": True, "excludeTmpdirEnvVar": True, "excludeSlashTmp": True}
native_id = "550e8400-e29b-41d4-a716-446655440000" if scenario.startswith("delete") else "original-native-id"
retained_writer = scenario == "delete-retained"
other_id = "550e8400-e29b-41d4-a716-446655440001"
child_id = "550e8400-e29b-41d4-a716-446655440003"


def reply(request, value):
    print(json.dumps({"id": request["id"], "result": value}), flush=True)


def thread():
    return {"id": native_id, "name": "Codex CLI conversation", "preview": "Original question", "cwd": str(root), "updatedAt": 1790000000, "status": {"type": "active" if scenario == "busy" else "notLoaded"}, "historyMode": "paginated" if scenario in ("paged", "loop", "summary", "changed") else "legacy", "turns": []}


def turn():
    return {"id": "original-turn", "status": "completed", "itemsView": "summary" if scenario == "summary" else "full", "items": [
        {"type": "userMessage", "id": "question", "content": [{"type": "text", "text": "Original question"}]},
        {"type": "commandExecution", "id": "command", "command": "fixture-command", "cwd": str(root), "status": "completed", "aggregatedOutput": "Recorded command output", "exitCode": 0},
        {"type": "agentMessage", "id": "answer", "text": "Original Codex answer"},
    ]}


for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    params = request.get("params", {})
    with (root / "calls.jsonl").open("a") as output:
        output.write(json.dumps({"method": method, "params": params, **({"pid": os.getpid()} if retained_writer else {})}) + "\n")
    if method == "initialize":
        reply(request, {"userAgent": "codex-fixture"})
    elif scenario.startswith("delete") and not (root / "native").exists() and method in ("thread/read", "thread/resume"):
        print(json.dumps({"id":request["id"],"error":{"code":-32600,"message":"no rollout found for thread id "+native_id}}),flush=True)
    elif method == "thread/list" and scenario.startswith("delete") and not (root / "native").exists():
        reply(request, {"data":[],"nextCursor":None})
    elif method == "thread/list":
        assert params["useStateDbOnly"] is True
        assert "cli" in params["sourceKinds"] and "appServer" in params["sourceKinds"]
        reply(request, {"data": [thread()], "nextCursor": None})
    elif method == "thread/search":
        # As 0.160.0 answers: each thread found, with the passage.
        assert "cli" in params["sourceKinds"] and params["searchTerm"]
        found = [{"thread": thread(), "snippet": "the parser timeout came from the pool"}] if params["searchTerm"] == "parser" else []
        reply(request, {"data": found, "nextCursor": None, "backwardsCursor": None})
    elif method == "thread/read":
        read_count += 1
        assert params["threadId"] == native_id or scenario.startswith("delete-batch") or retained_writer
        value = thread()
        if scenario.startswith("delete-batch") or retained_writer:
            value["id"] = params["threadId"]
        if scenario == "changed" and read_count > 1:
            value["updatedAt"] += 1
        if scenario == "wrong-read":
            value["id"] = "different-thread"
        if params.get("includeTurns"):
            assert value["historyMode"] == "legacy"
            value["turns"] = [turn()]
        reply(request, {"thread": value})
    elif method == "thread/turns/list":
        assert params["itemsView"] == "full" and params["sortDirection"] == "desc"
        reply(request, {"data": [turn()], "nextCursor": "repeated" if scenario == "loop" else None, "backwardsCursor": None})
    elif method == "thread/delete":
        if scenario.startswith("delete-batch"):
            import time
            selected = params["threadId"]
            if scenario == "delete-batch-lock" and selected == native_id:
                (root / "delete-started").touch()
                deadline = time.monotonic() + 8
                while not (root / "allow-delete").exists():
                    assert time.monotonic() < deadline, "batch gate timed out"
                    time.sleep(.01)
            if selected.endswith("0002"):
                print(json.dumps({"id": request["id"], "error": {"code": -32600, "message": "already has an active writer"}}), flush=True)
            else:
                marker = root / ("native-" + selected)
                if marker.exists():
                    marker.unlink()
                if selected == native_id and (root / "native").exists():
                    (root / "native").unlink()
                reply(request, {})
            continue
        assert params == {"threadId": native_id}
        if retained_writer:
            writer = root / ("writer-" + native_id)
            if writer.exists() and int(writer.read_text()) != os.getpid():
                print(json.dumps({"id": request["id"], "error": {"code": -32600, "message": "already has an active writer"}}), flush=True)
                continue
        if scenario in ("delete-foreign", "delete-unsupported"):
            message = "already has an active writer" if scenario == "delete-foreign" else "Unknown method thread/delete"
            print(json.dumps({"id":request["id"],"error":{"code":-32600,"message":message}}), flush=True)
        else:
            (root / "native").unlink()
            reply(request, {})
            print(json.dumps({"method":"thread/deleted","params":{"threadId":native_id}}),flush=True)
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method == "thread/resume":
        if scenario == "delete-opening":
            import time
            while not (root / "allow-resume").exists():
                time.sleep(.01)
        # Without its turns: the record is Synchord's own (and Codex 0.162 deprecates asking).
        assert (params["threadId"] == native_id or retained_writer) and params["excludeTurns"] is True
        if "approvalPolicy" in params:
            assert params["approvalPolicy"] == "on-request" and params["approvalsReviewer"] == "user" and params["sandbox"] == "workspace-write"
            approval = "on-request"
            sandbox = {"type": "workspaceWrite", "writableRoots": [], "networkAccess": False, "excludeTmpdirEnvVar": False, "excludeSlashTmp": False}
        value = thread()
        if retained_writer:
            value["id"] = params["threadId"]
            (root / ("writer-" + params["threadId"])).write_text(str(os.getpid()))
            if params["threadId"] == other_id:
                print(json.dumps({"method": "thread/started", "params": {"thread": {"id": child_id, "parentThreadId": other_id}}}), flush=True)
        if scenario == "wrong-resume":
            value["id"] = "different-thread"
        reply(request, {"thread": value, "model": "fixture", "reasoningEffort": "low", "approvalPolicy": approval, "approvalsReviewer": "user", "sandbox": sandbox})
    elif method == "turn/start":
        assert params["threadId"] == native_id or retained_writer
        assert params["approvalPolicy"] == approval and params["approvalsReviewer"] == "user"
        assert params["sandboxPolicy"] == sandbox
        reply(request, {"turn": {"id": "next-turn"}})
        print(json.dumps({"method": "turn/completed", "params": {"threadId": params["threadId"], "turn": {"id": "next-turn", "status": "completed"}}}), flush=True)
    elif method == "thread/unsubscribe":
        reply(request, {})
    elif "id" in request:
        print(json.dumps({"id": request["id"], "error": {"code": -32601, "message": "Unexpected fixture method: " + str(method)}}), flush=True)

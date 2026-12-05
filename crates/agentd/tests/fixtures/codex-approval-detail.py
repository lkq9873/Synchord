#!/usr/bin/python3
"""Local app-server protocol fixture for approval requests.

It answers the handshake, starts one turn, and asks for the two approvals the
app-server actually sends -- a file change and a command -- with the fields the
schema of Codex CLI 0.153.4 documents. It never loads a vendor account, a model
or a subscription.
"""
import json
import os
from pathlib import Path
import sys
import threading

if "--version" in sys.argv:
    print("codex-cli 0.153.4")
    sys.exit(0)

root = Path(os.environ["HOME"])
thread_id = "fixture-native-thread"
turn_id = "fixture-native-turn"
lock = threading.Lock()
answers = {}


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})


def notify(method, **params):
    send({"jsonrpc": "2.0", "method": method, "params": {"threadId": thread_id, "turnId": turn_id, **params}})


def ask(request_id, method, **params):
    """One approval, and the decision Synchord answered with."""
    done = threading.Event()
    answers[request_id] = (done, {})
    send({"jsonrpc": "2.0", "id": request_id, "method": method,
          "params": {"threadId": thread_id, "turnId": turn_id, **params}})
    done.wait(20)
    return answers.pop(request_id)[1]


def work(prompt):
    if prompt == "approval-boundaries":
        parent = {"type": "commandExecution", "id": "parent-command", "command": "wrapper --run",
                  "cwd": str(root), "status": "inProgress"}
        notify("item/started", item=parent)
        ask("approval-subcommand", "item/commandExecution/requestApproval",
            itemId=parent["id"], command="echo actual-subcommand", cwd=str(root / "child"),
            networkApprovalContext=None, additionalPermissions=None,
            availableDecisions=["accept", "decline"])
        ask("approval-many-paths", "item/commandExecution/requestApproval",
            itemId="many-paths", command="echo many-paths",
            additionalPermissions={"fileSystem": {"read": [f"/path/{i}" for i in range(20)]}},
            availableDecisions=["accept", "decline"])
        notify("turn/completed", turn={"id": turn_id, "status": "completed"})
        return
    # A patch the user is asked to allow. The approval request itself carries
    # no file list, so the item is what names the files.
    patch = {"type": "fileChange", "id": "fixture-patch", "status": "inProgress", "changes": [
        {"path": str(root / "src/main.rs"), "kind": {"type": "update"},
         "diff": "@@ -1,2 +1,2 @@\n-let old = 1;\n+let new = 2;\n"},
        {"path": str(root / "notes.md"), "kind": {"type": "add"}, "diff": "@@ -0,0 +1 @@\n+created\n"},
    ]}
    notify("item/started", item=patch)
    decision = ask("approval-patch", "item/fileChange/requestApproval",
                   itemId=patch["id"], startedAtMs=1, reason="Write outside the sandbox",
                   grantRoot=str(root), availableDecisions=["accept", "decline", "cancel"])
    notify("item/completed", item={**patch, "status": "completed"})

    # A sandboxed command asking for one host and two extra paths.
    command = {"type": "commandExecution", "id": "fixture-network", "command": "curl https://example.test/build",
               "cwd": str(root / "worktree"), "status": "inProgress",
               "commandActions": [{"type": "unknown", "command": "curl https://example.test/build"}]}
    notify("item/started", item=command)
    ask("approval-network", "item/commandExecution/requestApproval",
        itemId=command["id"], startedAtMs=2, kind="command",
        command="curl https://example.test/build", cwd=str(root / "worktree"),
        networkApprovalContext={"host": "example.test", "protocol": "https"},
        additionalPermissions={"fileSystem": {"entries": [
            {"access": "write", "path": {"type": "path", "path": "/etc/hosts"}},
            {"access": "read", "path": {"type": "glob_pattern", "pattern": "/var/log/**"}},
            {"access": "deny", "path": {"type": "path", "path": "/never/granted"}},
        ]}},
        availableDecisions=["accept", "acceptForSession", "decline"])
    notify("item/completed", item={**command, "status": "completed", "aggregatedOutput": "ok\n", "exitCode": 0})

    # An approval whose item was never announced: the request's own fields are
    # all there is, and they still beat a bare title.
    ask("approval-untracked", "item/commandExecution/requestApproval",
        itemId="never-announced", startedAtMs=3, command="rm -rf /tmp/scratch",
        cwd="/tmp", networkApprovalContext=None, additionalPermissions=None,
        availableDecisions=["accept", "decline"])

    # Input written into a terminal that is already running. `command` here is
    # the text to write, not a command line.
    ask("approval-stdin", "item/commandExecution/requestApproval",
        itemId=command["id"], startedAtMs=4, kind="writeStdin", command="  yes\n",
        availableDecisions=["accept", "decline"])

    notify("turn/completed", turn={"id": turn_id, "status": "completed"})
    send({"jsonrpc": "2.0", "method": "fixture/decisions", "params": {"patch": decision}})


for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if "result" in request or "error" in request:
        pending = answers.get(request.get("id"))
        if pending:
            pending[1].update(request.get("result") or {"error": request.get("error")})
            pending[0].set()
        continue
    if method == "initialize":
        reply(request, {"userAgent": "Synchord local approval fixture"})
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture (no model call)", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method in ("thread/start", "thread/resume"):
        reply(request, {"thread": {"id": thread_id}})
    elif method == "turn/start":
        reply(request, {"turn": {"id": turn_id}})
        prompt = request.get("params", {}).get("input", [{}])[0].get("text", "")
        threading.Thread(target=work, args=(prompt,), daemon=True).start()
    elif "id" in request:
        reply(request, {})

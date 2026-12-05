#!/usr/bin/python3
"""Local app-server protocol fixture for taking a Codex thread back to before
a turn: `turn/start` keeps the user message's `clientId` as Codex 0.160.0
does, `thread/turns/list` lists the turns newest first, and `thread/revert`
keeps the turns before the one named and announces `thread/reverted`, as it
answered a loopback model on 2026-10-05; `feedback/upload` is recorded and
answered as its schema says. `thread/shellCommand` answers `{}` and runs a
turn of Codex's own holding only a `commandExecution` item of source
`userShell`, as 0.171.0 did on 2026-11-23; a message saying UNNAMED is kept
without its `clientId`, as Codex holds a message no client named. No vendor
account, model or subscription is involved.
"""
import json
import os
import sys
import threading

if "--version" in sys.argv:
    print("codex-cli 0.160.0")
    sys.exit(0)

HOME = os.environ.get("HOME", ".")
thread_id = "fixture-native-thread"
lock = threading.Lock()
turns = []  # oldest first: {"id", "clientId", "text", "shellItem"}
features = {}  # config.toml's [features], as written


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})


def notify(method, **params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def log(payload):
    with open(os.path.join(HOME, "codex-requests.jsonl"), "a", encoding="utf-8") as handle:
        handle.write(json.dumps(payload) + "\n")


counter = 0
for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if "result" in request or "error" in request:
        continue
    params = request.get("params") or {}
    if method == "initialize":
        reply(request, {"userAgent": "Synchord local revert fixture"})
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture (no model call)", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method in ("thread/start", "thread/resume"):
        reply(request, {"thread": {"id": thread_id}})
    elif method == "turn/start":
        counter += 1
        native = f"codex-turn-{counter}"
        text = "".join(part.get("text", "") for part in params.get("input") or [] if isinstance(part, dict))
        client = None if "UNNAMED" in text else params.get("clientUserMessageId")
        turns.append({"id": native, "clientId": client, "text": text, "shellItem": None})
        log({"method": method, "text": text, "clientUserMessageId": params.get("clientUserMessageId")})
        reply(request, {"turn": {"id": native, "status": "inProgress"}})
        here = {"threadId": thread_id, "turnId": native}
        notify("turn/started", turn={"id": native, "status": "inProgress"}, threadId=thread_id)
        # What the model was given: every message the thread still holds.
        saw = "Saw: " + " | ".join(turn["text"] for turn in turns)
        notify("item/agentMessage/delta", itemId=f"msg-{counter}", delta=saw, **here)
        notify("item/completed", item={"type": "agentMessage", "id": f"msg-{counter}", "text": saw}, **here)
        notify("turn/completed", turn={"id": native, "status": "completed"}, threadId=thread_id)
    elif method == "thread/shellCommand":
        log({"method": method, "command": params.get("command")})
        reply(request, {})
        counter += 1
        native = f"codex-shell-{counter}"
        item = {"type": "commandExecution", "id": f"shell-item-{counter}", "source": "userShell",
                "command": f"/bin/bash -lc '{params.get('command')}'", "cwd": "/w", "status": "inProgress",
                "commandActions": [], "aggregatedOutput": None, "exitCode": None, "durationMs": None}
        turns.append({"id": native, "clientId": None, "shellItem": item["id"],
                      "text": f"<user_shell_command>{params.get('command')}</user_shell_command>"})
        here = {"threadId": thread_id, "turnId": native}
        notify("turn/started", turn={"id": native, "status": "inProgress"}, threadId=thread_id)
        notify("item/started", item=item, **here)
        notify("item/completed", item=dict(item, status="completed", aggregatedOutput="out\n", exitCode=0, durationMs=3), **here)
        notify("turn/completed", turn={"id": native, "status": "completed"}, threadId=thread_id)
    elif method == "thread/turns/list":
        def items(turn):
            if turn["shellItem"]:
                return [{"type": "commandExecution", "id": turn["shellItem"], "source": "userShell",
                         "command": turn["text"], "status": "completed"}]
            return [{"type": "userMessage", "id": f"user-{turn['id']}", "clientId": turn["clientId"],
                     "content": [{"type": "text", "text": turn["text"]}]}]
        data = [{"id": turn["id"], "status": "completed", "items": items(turn)} for turn in reversed(turns)]
        reply(request, {"data": data, "nextCursor": None})
    elif method == "thread/revert":
        log({"method": method, "params": params})
        before = params.get("beforeTurnId")
        at = next((index for index, turn in enumerate(turns) if turn["id"] == before), None)
        if at is None:
            send({"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32600, "message": f"turn not found: {before}"}})
            continue
        del turns[at:]
        reply(request, {"thread": {"id": thread_id, "turns": []}})
        notify("thread/status/changed", threadId=thread_id, status={"type": "idle"})
        notify("thread/reverted", threadId=thread_id)
    elif method == "experimentalFeature/list":
        # As 0.160.0 lists them: most stable or in development, a few in beta.
        reply(request, {"data": [
            {"name": "goals", "stage": "stable", "enabled": True, "defaultEnabled": True, "displayName": None},
            {"name": "prevent_idle_sleep", "stage": "beta", "enabled": features.get("prevent_idle_sleep", False),
             "defaultEnabled": False, "displayName": "Prevent sleep while running",
             "description": "Keep the computer awake while Codex works.", "announcement": ""},
            {"name": "artifact", "stage": "underDevelopment", "enabled": False, "defaultEnabled": False, "displayName": None},
        ], "nextCursor": None})
    elif method == "config/batchWrite":
        log({"method": method, "params": params})
        for edit in params.get("edits") or []:
            if edit.get("keyPath", "").startswith("features."):
                features[edit["keyPath"][len("features."):]] = edit.get("value")
        reply(request, {"status": "ok", "version": "sha256:fixture", "filePath": os.path.join(HOME, ".codex", "config.toml")})
    elif method == "externalAgentConfig/detect":
        # As 0.160.0 found a stand-in Claude Code setup.
        log({"method": method, "params": params})
        reply(request, {"connectors": [], "items": [
            {"itemType": "SKILLS", "description": "Migrate skills from ~/.claude/skills to ~/.agents/skills", "cwd": None,
             "details": {"plugins": [], "skills": [{"name": "release-notes"}], "sessions": [], "mcpServers": [], "hooks": [], "subagents": [], "commands": []}},
            {"itemType": "AGENTS_MD", "description": "Migrate /w/CLAUDE.md to /w/AGENTS.md", "cwd": params["cwds"][0], "details": None},
        ]})
    elif method == "externalAgentConfig/import":
        log({"method": method, "params": params})
        reply(request, {"importId": "import-1"})
        # Naming no thread: every conversation of the process hears these.
        results = [{"itemType": item["itemType"], "successes": [{"itemType": item["itemType"], "cwd": item.get("cwd"), "source": "release-notes", "target": "release-notes", "title": None}], "failures": []}
                   for item in params["migrationItems"]]
        notify("externalAgentConfig/import/progress", importId="import-1", itemTypeResults=results[:1])
        notify("externalAgentConfig/import/completed", importId="import-1", itemTypeResults=results)
    elif method == "feedback/upload":
        # Recorded, never sent anywhere.
        log({"method": method, "params": params})
        reply(request, {"threadId": params.get("threadId") or thread_id, "promptHash": None})
    elif "id" in request:
        reply(request, {})

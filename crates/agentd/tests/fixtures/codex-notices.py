#!/usr/bin/python3
"""Local app-server protocol fixture for what Codex says besides its reply.

A configuration warning that names no thread, sent before any turn, and in a
turn: a warning, a model reroute, safety buffering (twice), a blocking hook,
a quiet hook, a compaction and a sleep, with the shapes of Codex CLI 0.160.0's
schema (`generate-json-schema --experimental`). No vendor account, model or
subscription is involved.
"""
import json
import sys
import threading

if "--version" in sys.argv:
    print("codex-cli 0.160.0")
    sys.exit(0)

thread_id = "fixture-native-thread"
turn_id = "fixture-native-turn"
lock = threading.Lock()


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})


def notify(method, **params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def turn():
    here = {"threadId": thread_id, "turnId": turn_id}
    # Two reasoning items in a row, each one summary part at index 0, as a
    # model whose summaries are headings alone streams them.
    for index, heading in enumerate(["**Checking the build**", "**Reading the log**"]):
        reasoning = {"type": "reasoning", "id": f"reasoning-{index}", "summary": [], "content": []}
        notify("item/started", item=reasoning, **here)
        notify("item/reasoning/summaryPartAdded", itemId=reasoning["id"], summaryIndex=0, **here)
        notify("item/reasoning/summaryTextDelta", itemId=reasoning["id"], summaryIndex=0, delta=heading, **here)
        notify("item/completed", item=dict(reasoning, summary=[heading]), **here)
    notify("warning", message="Skill budget exceeded; some skills were left out.", threadId=thread_id)
    notify("model/rerouted", fromModel="gpt-5.6", toModel="gpt-5.6-mini", reason="highRiskCyberActivity", **here)
    for _ in range(2):
        notify("model/safetyBuffering/updated", model="gpt-5.6", reasons=["cyber"], showBufferingUi=True,
               useCases=[], fasterModel="gpt-5.6-mini", **here)
    hook = {"id": "hook-1", "displayOrder": 0, "eventName": "preToolUse", "executionMode": "sync",
            "handlerType": "command", "scope": "turn", "sourcePath": "/home/u/.codex/hooks.json",
            "startedAt": 1, "entries": []}
    notify("hook/started", run={**hook, "status": "running"}, **here)
    notify("hook/completed", run={**hook, "status": "blocked", "entries": [{"kind": "stop", "text": "No pushes on Fridays."}]}, **here)
    notify("hook/completed", run={**hook, "id": "hook-2", "status": "completed", "entries": [{"kind": "context", "text": "for the model"}]}, **here)
    compaction = {"type": "contextCompaction", "id": "compaction-1"}
    notify("item/started", item=compaction, startedAtMs=2, **here)
    notify("item/completed", item=compaction, completedAtMs=3, **here)
    notify("thread/compacted", **here)
    sleep = {"type": "sleep", "id": "sleep-1", "durationMs": 90000}
    notify("item/started", item=sleep, startedAtMs=4, **here)
    notify("item/completed", item=sleep, completedAtMs=5, **here)
    notify("thread/name/updated", threadId=thread_id, threadName="Synchord's own name")
    notify("skills/changed")
    notify("turn/completed", turn={"id": turn_id, "status": "completed"}, threadId=thread_id)


for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if "result" in request or "error" in request:
        continue
    if method == "initialize":
        reply(request, {"userAgent": "Synchord local notices fixture"})
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture (no model call)", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method in ("thread/start", "thread/resume"):
        reply(request, {"thread": {"id": thread_id}})
        # Before any turn, naming no thread: every conversation hears it.
        notify("configWarning", summary="Unknown key `foo` in config.toml", details="It was ignored.")
    elif method == "thread/shellCommand":
        # As Codex CLI 0.160.0 answered offline on 2026-10-05: an empty
        # answer, then a turn of Codex's own with a `userShell` command.
        reply(request, {})
        shell_turn = "fixture-shell-turn"
        command = request["params"]["command"]
        item = {"type": "commandExecution", "id": "shell-item", "command": f"/bin/bash -lc '{command}'",
                "cwd": "/w", "processId": None, "source": "userShell", "status": "inProgress",
                "commandActions": [{"type": "unknown", "command": command}], "aggregatedOutput": None,
                "exitCode": None, "durationMs": None}
        notify("turn/started", threadId=thread_id, turn={"id": shell_turn, "status": "inProgress"})
        notify("item/started", item=item, threadId=thread_id, turnId=shell_turn, startedAtMs=1)
        notify("item/completed", item=dict(item, status="completed", aggregatedOutput="hello\n", exitCode=0, durationMs=11),
               threadId=thread_id, turnId=shell_turn, completedAtMs=2)
        notify("turn/completed", threadId=thread_id, turn={"id": shell_turn, "status": "completed"})
    elif method == "turn/start":
        reply(request, {"turn": {"id": turn_id}})
        notify("turn/started", threadId=thread_id, turn={"id": turn_id, "status": "inProgress"})
        threading.Thread(target=turn, daemon=True).start()
    elif "id" in request:
        reply(request, {})

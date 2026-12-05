#!/usr/bin/python3
"""Grok child sessions, shaped as 1.0.46 sent them on 2026-10-05.

No credentials and no model. The parent notification names the child, then
the child speaks under its own session id.
"""
import json
import os
from pathlib import Path
import sys
import time

SESSION = "grok-parent"


def send(value):
    print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def notify(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def spawn(child, description, parent, resumed_from=None, run="wf_1"):
    update = {
        "sessionUpdate": "subagent_spawned",
        "subagent_id": child,
        "attempt_id": "attempt-" + child,
        "parent_session_id": parent,
        "child_session_id": child,
        "subagent_type": "general-purpose",
        "description": description,
        "effective_context_source": "resumed" if resumed_from else "new",
        "capability_mode": "read-only",
        "model": "grok-fixture",
        "workflow_run_id": run,
    }
    if resumed_from:
        update["resumed_from"] = resumed_from
    notify(
        "_x.ai/session_notification",
        {
            "sessionId": SESSION,
            "update": update,
            "_meta": {"agentTimestampMs": 1791208972628},
        },
    )


def chunk(session, kind, text, prompt_id=None, prompt_index=None, stamp=1791208972669):
    update = {"sessionUpdate": kind, "content": {"type": "text", "text": text}}
    if prompt_index is not None:
        update["_meta"] = {"modelId": "grok-fixture", "promptIndex": prompt_index}
    meta = {"agentTimestampMs": stamp, "eventId": session + "-e"}
    if prompt_id:
        meta["promptId"] = prompt_id
        meta["chunkId"] = 1
    notify("session/update", {"sessionId": session, "update": update, "_meta": meta})


def tool_diff(session, path, new, tool_id):
    notify(
        "session/update",
        {
            "sessionId": session,
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": tool_id,
                "status": "completed",
                "title": "Edit `%s`" % path,
                "content": [
                    {"type": "diff", "path": path, "oldText": "", "newText": new}
                ],
            },
        },
    )


def finish(child, output, status="completed", will_wake=False):
    notify(
        "_x.ai/session_notification",
        {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "subagent_finished",
                "subagent_id": child,
                "attempt_id": "attempt-" + child,
                "child_session_id": child,
                "status": status,
                "tool_calls": 0,
                "turns": 1,
                "duration_ms": 133,
                "tokens_used": 12,
                "output": output,
                "will_wake": will_wake,
            },
            "_meta": {"agentTimestampMs": 1791208972781},
        },
    )


def begin(frame, text):
    notify(
        "_x.ai/queue/changed",
        {
            "sessionId": SESSION,
            "entries": [],
            "runningPromptId": f"prompt-{frame['id']}",
            "runningText": text,
            "runningKind": "prompt",
        },
    )


def finish_turn(frame, late=False):
    prompt = f"prompt-{frame['id']}"
    notify("_x.ai/queue/changed", {"sessionId": SESSION, "entries": []})
    notify(
        "_x.ai/session_notification",
        {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "turn_completed",
                "prompt_id": prompt,
                "stop_reason": "end_turn",
            },
        },
    )
    reply(frame, {"stopReason": "end_turn"})
    if late:
        # A native completion notice does not mean Synchord has finished its
        # asynchronous prompt task. The harness releases this only after it
        # has observed that completed turn in the journal.
        release = Path(os.environ["HOME"]) / "release-late-child-diff"
        deadline = time.monotonic() + 10
        while not release.exists():
            if time.monotonic() >= deadline:
                raise RuntimeError("harness did not release the late child diff")
            time.sleep(0.005)
        tool_diff("child-hold", "late-only.txt", "LATE_DIFF_LINE\n", "edit-hold")


def spawned(frame):
    notify(
        "session/update",
        {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "PARENT_LAUNCH"},
            },
        },
    )
    spawn("child-1", "research-planner", SESSION)
    chunk("child-1", "user_message_chunk", "CHILD_USER_", prompt_index=0, stamp=1791208972669)
    chunk("child-1", "user_message_chunk", "COUNT_ONE", prompt_index=0, stamp=1791208972670)
    chunk(
        "child-1",
        "agent_message_chunk",
        "CHILD_NOTE_",
        prompt_id="prompt-child",
        stamp=1791208972739,
    )
    chunk(
        "child-1",
        "agent_message_chunk",
        "FOUR",
        prompt_id="prompt-child",
        stamp=1791208972740,
    )
    notify(
        "session/update",
        {
            "sessionId": "child-1",
            "update": {"sessionUpdate": "available_commands_update", "availableCommands": []},
        },
    )
    chunk(
        "foreign-child",
        "agent_message_chunk",
        "FOREIGN_CHILD_MUST_NOT_SURFACE",
        prompt_id="prompt-foreign",
    )
    spawn("child-nested", "nested-reader", "child-1")
    chunk("child-nested", "agent_message_chunk", "NESTED_NOTE", prompt_id="prompt-nested")
    finish("child-nested", "NESTED_NOTE")
    tool_diff("child-1", "child-only.txt", "CHILD_DIFF_LINE\n", "edit-child-1")
    finish("child-1", "CHILD_NOTE_FOUR")
    spawn("child-1b", "research-planner", SESSION, resumed_from="child-1")
    chunk(
        "child-1b",
        "user_message_chunk",
        "RESUMED_QUESTION",
        prompt_index=1,
        stamp=1791208973000,
    )
    chunk(
        "child-1b",
        "agent_message_chunk",
        "RESUMED_NOTE",
        prompt_id="prompt-resumed",
        stamp=1791208973010,
    )
    finish("child-1b", "RESUMED_NOTE")
    spawn("child-odd", "odd-one", SESSION)
    finish("child-odd", "ODD_OUTPUT", status="cancelled")
    spawn("child-wake", "sleeper", SESSION)
    chunk("child-wake", "agent_message_chunk", "STILL_WORKING", prompt_id="prompt-wake")
    spawn("child-hold", "holder", SESSION)
    chunk("child-hold", "agent_message_chunk", "STILL_HOLDING", prompt_id="prompt-hold")
    finish_turn(frame, late=True)


if "--version" in sys.argv:
    print("grok 1.0.46 (fixture) [stable]")
    sys.exit(0)
if len(sys.argv) >= 2 and sys.argv[1] == "models":
    print("* grok-4.5")
    sys.exit(0)

for line in sys.stdin:
    frame = json.loads(line)
    if "method" not in frame:
        continue
    method = frame["method"]
    params = frame.get("params") or {}
    if method == "initialize":
        reply(
            frame,
            {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "promptCapabilities": {"image": False},
                },
                "authMethods": [],
            },
        )
    elif method == "session/new" or method == "session/load":
        reply(
            frame,
            {
                "sessionId": SESSION,
                "models": {
                    "currentModelId": "grok-4.5",
                    "availableModels": [
                        {
                            "modelId": "grok-4.5",
                            "name": "Grok 4.5",
                            "_meta": {
                                "reasoningEffort": "low",
                                "reasoningEfforts": [{"value": "low", "label": "Low Effort"}],
                            },
                        }
                    ],
                },
            },
        )
    elif method == "_x.ai/commands/list":
        reply(
            frame,
            {
                "availableCommands": [
                    {"name": "agents", "description": "Native agents", "input": None},
                    {"name": "subagents", "description": "Native subagents", "input": None},
                    {"name": "compact", "description": "Compact", "input": None},
                ]
            },
        )
    elif method == "session/prompt":
        text = "".join(
            block.get("text", "")
            for block in params.get("prompt") or []
            if isinstance(block, dict)
        )
        begin(frame, text)
        if text.startswith("/spawn-children"):
            spawned(frame)
        else:
            notify(
                "session/update",
                {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "Done."},
                    },
                },
            )
            finish_turn(frame)
    elif method == "_x.ai/subagent/cancel":
        sub = params.get("subagentId") or ""
        if sub:
            finish(sub, "", status="cancelled")
        reply(
            frame,
            {
                "result": {
                    "subagentId": sub,
                    "cancelled": True,
                    "outcome": {"kind": "cancelled"},
                }
            },
        )
    elif "id" in frame:
        reply(frame, {})

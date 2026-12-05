#!/usr/bin/python3
"""Grok Build fixture for what one turn records.

Repeats one command list, then a real change, and sends the notifications
1.0.46 was observed to emit beside the transcript. No credentials and no
model.
"""
import json
import sys

SESSION_ID = "grok-record-session"
DESC = "d" * 200
REPEATS = 400
AFTER = 50
DELTAS = 517


def send(value):
    print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def notify(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def catalog(extra=False):
    commands = [
        {
            "name": f"cmd{index}",
            "description": DESC,
            "input": {"hint": "<argument>"},
        }
        for index in range(40)
    ]
    commands.append(
        {
            "name": "goal",
            "description": "Set, manage, or check an autonomous goal",
            "input": {"hint": "<objective>"},
        }
    )
    if extra:
        commands.append(
            {
                "name": "extra",
                "description": "Added after the repeated list",
                "input": {"hint": "<value>"},
            }
        )
    return commands


def commands(commands):
    notify(
        "session/update",
        {
            "sessionId": SESSION_ID,
            "update": {
                "sessionUpdate": "available_commands_update",
                "availableCommands": commands,
            },
        },
    )


def session_note(update_name, **fields):
    update = {"sessionUpdate": update_name}
    update.update(fields)
    notify(
        "_x.ai/session_notification",
        {"sessionId": SESSION_ID, "update": update},
    )


def flood():
    same = catalog(False)
    for _ in range(REPEATS):
        commands(same)
    commands([])
    commands([{"name": " ", "description": "blank"}])
    for index in range(DELTAS):
        session_note(
            "tool_call_delta_chunk",
            tool_call_id="call-1",
            tool_index=0,
            name="run_terminal_command",
            arguments_delta="x",
        )
    session_note(
        "response_completed",
        usage={
            "input_tokens": 8,
            "output_tokens": 2,
            "reasoning_tokens": 0,
            "cache_read_input_tokens": 0,
            "cache_creation_input_tokens": 0,
        },
    )
    session_note("pending_interaction", kind="permission", tool_call_id="call-1")
    session_note("interaction_resolved", tool_call_id="call-1")
    session_note("session_summary_generated", session_summary="summary")
    session_note("last_turn_summary", prompt_id="prompt-1", summary="summary")
    session_note(
        "subagent_progress",
        subagent_id="child-1",
        child_session_id="child-session",
        turn_count=1,
        tool_call_count=1,
    )
    session_note(
        "retry_state",
        type="failed",
        error_type="serialization",
        message="model transport failed",
    )
    notify(
        "session/update",
        {
            "sessionId": SESSION_ID,
            "update": {"sessionUpdate": "session_info_update", "title": "ignored title"},
        },
    )
    notify(
        "_x.ai/mcp_initialized",
        {"sessionId": SESSION_ID, "mcpToolCount": 0, "elapsedMs": 0},
    )
    notify(
        "_x.ai/session/prompt_complete",
        {"sessionId": SESSION_ID, "promptId": "prompt-1", "stopReason": "end_turn"},
    )
    notify(
        "_x.ai/task_backgrounded",
        {
            "sessionId": SESSION_ID,
            "update": {
                "sessionUpdate": "task_backgrounded",
                "tool_call_id": "call-1",
                "task_id": "task-1",
                "command": "printf hi",
            },
        },
    )
    notify(
        "_x.ai/sessions/changed",
        {"upserted": [{"sessionId": "other-session", "modelId": "grok-4.5"}]},
    )
    changed = catalog(True)
    commands(changed)
    for _ in range(AFTER):
        commands(changed)
    # Kept: a kind this adapter does not know yet still has to be recorded.
    session_note("monitor_event", event_text="probe")


if "--version" in sys.argv:
    print("grok 1.0.46 (fixture) [stable]")
    sys.exit(0)

for line in sys.stdin:
    frame = json.loads(line)
    if "method" not in frame:
        continue
    method = frame["method"]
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
                "_meta": {"agentVersion": "1.0.46"},
            },
        )
    elif method == "session/new" or method == "session/load":
        reply(
            frame,
            {
                "sessionId": SESSION_ID,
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
        reply(frame, {"availableCommands": catalog(False)})
    elif method == "_x.ai/session/info":
        reply(
            frame,
            {"context": {"used": 10, "total": 1000, "freeTokens": 990, "usagePct": 1}},
        )
    elif method == "session/prompt":
        flood()
        reply(frame, {"stopReason": "end_turn"})
    elif "id" in frame:
        reply(frame, {})

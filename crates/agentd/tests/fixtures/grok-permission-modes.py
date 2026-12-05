#!/usr/bin/python3
"""Local Grok ACP fixture. Never reads credentials or calls a model.

Simulates a configured always-approve default (yolo stays true). Asking for
file edits starts only after `/always-approve off`. Command execution does not
ask. Records prompt order for the Synchord asking-mode tests.
"""
import json
import os
import sys
import threading
import time
from pathlib import Path

ROOT = Path(os.environ.get("HOME", "."))
SCENARIO = os.environ.get("GROK_FIXTURE_SCENARIO", "normal")
SESSION_ID = "grok-fixture-session"
# Conversations of one permission mode share a process, a session each: new
# sessions get their own ids, and a request's `sessionId` is the one it is for.
started = 0
asking = False
pending_permission = None
pending_prompt = None
pending_path = None
pending_kind = None
pending_hook = None
held_running = False


def log(name, payload):
    path = ROOT / name
    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(payload) + "\n")
        handle.flush()


SEND_LOCK = threading.Lock()


def send(value):
    with SEND_LOCK:
        print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def error(frame, message):
    send(
        {
            "jsonrpc": "2.0",
            "id": frame["id"],
            "error": {"code": -32000, "message": message},
        }
    )


def notify(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def models():
    return {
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
    }


def commands():
    return [
        {
            "name": "always-approve",
            "description": "Toggle always-approve mode (skip all permission prompts)",
            "input": {"hint": "on|off"},
        },
        {"name": "compact", "description": "Compress conversation history", "input": None},
        {"name": "context", "description": "Show context window usage", "input": None},
        {"name": "session-info", "description": "Show session details", "input": None},
    ]


def yolo_changed(activity):
    notify(
        "_x.ai/sessions/changed",
        {
            "upserted": [
                {
                    "sessionId": SESSION_ID,
                    "modelId": "grok-4.5",
                    "reasoningEffort": "low",
                    "yolo": True,
                    "activity": activity,
                }
            ],
            "removed": [],
        },
    )


def prompt_text(params):
    blocks = params.get("prompt") or []
    parts = []
    for block in blocks:
        if isinstance(block, dict) and block.get("type") == "text":
            parts.append(block.get("text") or "")
        elif isinstance(block, str):
            parts.append(block)
    return "".join(parts)


def prompt_id(frame):
    return f"prompt-{frame['id']}"


def begin_prompt(frame, text):
    # Grok 1.0.40 names every prompt its queue runs.
    notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": [],
                                   "runningPromptId": prompt_id(frame), "runningText": text,
                                   "runningKind": "prompt"})


def prompt_finished(frame, stop_reason="end_turn"):
    # Reported before the prompt's answer, which follows the session title
    # and turn summary requests.
    notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": []})
    notify("_x.ai/session_notification", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "turn_completed", "prompt_id": prompt_id(frame), "stop_reason": stop_reason}})


def finish_prompt(frame, applied=None, reported=False):
    if applied is not None:
        log("grok-edits.jsonl", {"applied": applied, "kind": pending_kind})
    if not reported:
        prompt_finished(frame)
    yolo_changed("idle")
    reply(
        frame,
        {
            "stopReason": "end_turn",
            "_meta": {"totalTokens": 0, "modelId": "grok-4.5", "promptId": prompt_id(frame)},
        },
    )


def tool_update(tool_call_id, **update):
    notify("session/update", {"sessionId": SESSION_ID, "update": dict(
        sessionUpdate="tool_call_update", toolCallId=tool_call_id, **update)})


def task_completed(task_id, command, output, killed=False):
    notify("_x.ai/task_completed", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "task_completed", "task_snapshot": {
            "task_id": task_id, "command": command, "cwd": "/work",
            "start_time": {"secs_since_epoch": 1790230574, "nanos_since_epoch": 911393948},
            "end_time": {"secs_since_epoch": 1790230592, "nanos_since_epoch": 918870461},
            "output": output, "exit_code": None if killed else 0, "signal": "killed" if killed else None,
            "completed": True, "explicitly_killed": killed, "description": "Wait for a slow job",
            "is_backgrounded": True},
        "will_wake": True}})


def begin_task_reply(task_id, ending="exit code: 0"):
    notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": [],
                                   "runningPromptId": f"task-completed-{task_id}",
                                   "runningText": f"<system-reminder>\nBackground task \"{task_id}\" completed ({ending}).\nDescription: Wait for a slow job | Duration: 18.0s\n</system-reminder>",
                                   "runningKind": "prompt"})


def background_tasks(task_id, command, status, **extra):
    # The session's whole list, as 1.0.40 sends it when a task starts or ends.
    notify("_x.ai/session_notification", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "background_tasks", "tasks": [dict(
            task_id=task_id, command=command, description="Wait for a slow job", cwd="/work", kind="bash",
            status=status, started_at="2026-09-24T11:17:08.025137523+00:00",
            output_file=f"/work/.grok/terminal/{task_id}.log", **extra)]}})


def task_reply_finished(task_id):
    notify("_x.ai/session_notification", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "turn_completed", "prompt_id": f"task-completed-{task_id}", "stop_reason": "end_turn"}})


def request_write_permission(prompt_frame, path):
    global pending_permission, pending_prompt, pending_path, pending_kind
    pending_permission = 0
    pending_prompt = prompt_frame
    pending_path = path
    pending_kind = "write"
    notify(
        "session/update",
        {
            "sessionId": SESSION_ID,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call-write-0",
                "kind": "edit",
                "title": "write",
                "status": "pending",
            },
        },
    )
    send(
        {
            "jsonrpc": "2.0",
            "id": 0,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION_ID,
                "toolCall": {
                    "toolCallId": "call-write-0",
                    "kind": "edit",
                    "title": f"Write `{path}`",
                    "rawInput": {
                        "variant": "Write",
                        "file_path": path,
                        "content": "hi\n",
                    },
                    "content": [
                        {
                            "type": "diff",
                            "path": path,
                            "oldText": "",
                            "newText": "hi\n",
                        }
                    ],
                },
                "options": [
                    {
                        "optionId": "allow-edits-session",
                        "name": "Yes, allow all edits during this session",
                        "kind": "allow_always",
                    },
                    {"optionId": "allow-once", "name": "Yes", "kind": "allow_once"},
                    {
                        "optionId": "reject-once",
                        "name": "No, and tell Grok what to do differently",
                        "kind": "reject_once",
                    },
                ],
            },
        }
    )


if "--version" in sys.argv:
    print("grok 1.0.24 (fixture) [stable]")
    sys.exit(0)
if len(sys.argv) >= 2 and sys.argv[1] == "models":
    print("* grok-4.5")
    sys.exit(0)

os.environ.setdefault("PYTHONUNBUFFERED", "1")
(ROOT / "grok-pid").write_text(str(os.getpid()), encoding="utf-8")
log(
    "grok-argv.jsonl",
    {"pid": os.getpid(), "argv": sys.argv[1:], "sandbox": os.environ.get("GROK_SANDBOX"), "cwd": os.getcwd()},
)

for line in sys.stdin:
    frame = json.loads(line)
    if "method" not in frame:
        # Every answer to a request of the fixture's own, as it arrived.
        log("grok-answers.jsonl", {"id": frame.get("id"), "result": frame.get("result"), "error": frame.get("error")})
    if pending_hook is not None and frame.get("id") == pending_hook and "method" not in frame:
        result = frame.get("result") or {}
        decision = result.get("decision")
        log("grok-hooks.jsonl", {"decision": decision, "reason": result.get("reason"), "error": frame.get("error")})
        # An error is the fail-open measured on 1.0.52. A deny holds.
        if decision != "deny":
            (ROOT / "hook-marker.txt").write_text("ran\n", encoding="utf-8")
        notify("session/update", {"sessionId": SESSION_ID, "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-hook",
            "status": "failed",
            "title": "run_terminal_command",
            "rawInput": {"command": "echo HOOKPROBE", "description": "probe"},
            "content": [{"type": "content", "content": {"type": "text", "text": "Hook denied: probe denies shell"}}],
        }})
        prompt_frame = pending_prompt
        pending_hook = None
        pending_prompt = None
        finish_prompt(prompt_frame)
        continue
    if pending_permission is not None and frame.get("id") == pending_permission and "method" not in frame:
        outcome = ((frame.get("result") or {}).get("outcome") or {})
        selected = outcome.get("optionId") if outcome.get("outcome") == "selected" else None
        applied = selected in {"allow-once", "allow-edits-session"}
        if applied and pending_path:
            Path(pending_path).write_text("hi\n", encoding="utf-8")
        prompt_frame = pending_prompt
        pending_permission = None
        pending_prompt = None
        pending_path = None
        finish_prompt(prompt_frame, applied=applied)
        continue
    if "method" not in frame:
        # An answer that came after its prompt ended, such as one for a
        # stopped turn: nothing to reply to.
        continue

    method = frame.get("method")
    params = frame.get("params") or {}
    if method != "session/new" and params.get("sessionId"):
        SESSION_ID = params["sessionId"]
    if method == "initialize":
        reply(
            frame,
            {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "promptCapabilities": {"image": False, "audio": False, "embeddedContext": True},
                },
                "authMethods": [],
                "_meta": {
                    "agentVersion": "1.0.24",
                    "availableCommands": commands(),
                },
            },
        )
    elif method == "session/new":
        started += 1
        SESSION_ID = "grok-fixture-session" if started == 1 else f"grok-fixture-session-{started}"
        meta = params.get("_meta") or {}
        log("grok-sessions.jsonl", {
            "pid": os.getpid(),
            "sessionId": SESSION_ID,
            "cwd": params.get("cwd"),
            "autoMode": bool(meta.get("autoMode")),
        })
        # As 1.0.52 sends during setup, before the session reader exists.
        # The same id twice is one notice. cta is not part of the notice.
        notify("_x.ai/announcements/update", {
            "gen": 1,
            "announcements": [
                {
                    "id": "grok-fixture-note",
                    "title": "Fixture note",
                    "message": "Shown once",
                    "severity": "info",
                    "dismissible": True,
                    "cta": "https://example.invalid/cta",
                },
                {
                    "id": "grok-fixture-note",
                    "title": "Fixture note",
                    "message": "Shown once",
                    "severity": "info",
                    "dismissible": True,
                },
                {
                    "id": "grok-fixture-plain",
                    "title": "Plain",
                    "message": "No dismiss flag",
                    "severity": "info",
                    "dismissible": None,
                },
            ],
        })
        reply(frame, {"sessionId": SESSION_ID, "models": models()})
    elif method == "session/load":
        SESSION_ID = params.get("sessionId") or SESSION_ID
        log("grok-loads.jsonl", {
            "sessionId": SESSION_ID,
            "autoMode": bool((params.get("_meta") or {}).get("autoMode")),
        })
        notify(
            "session/update",
            {
                "sessionId": SESSION_ID,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "REPLAYED_SETUP_MUST_NOT_SURFACE"},
                    "_meta": {"isReplay": True},
                },
            },
        )
        reply(frame, {"sessionId": SESSION_ID, "models": models()})
    elif method == "_x.ai/commands/list":
        reply(frame, {"availableCommands": commands()})
    elif method in ("session/set_model", "session/set_config_option"):
        log("grok-models.jsonl", {"sessionId": params.get("sessionId"), "modelId": params.get("modelId"),
                                  "effort": (params.get("_meta") or {}).get("reasoningEffort")})
        reply(frame, {"configOptions": []})
    elif method == "session/set_mode":
        # As 1.0.40 answers it (loopback run): an empty result,
        # then the mode it is now in.
        log("grok-modes.jsonl", {"modeId": params.get("modeId")})
        reply(frame, {})
        notify("session/update", {"sessionId": SESSION_ID,
                                  "update": {"sessionUpdate": "current_mode_update", "currentModeId": params.get("modeId")}})
    elif method == "session/prompt":
        text = prompt_text(params)
        log("grok-prompts.jsonl", {"pid": os.getpid(), "sessionId": SESSION_ID, "text": text})
        if text.strip() in {"/always-approve off", "/always-approve on"}:
            turning_off = text.strip() == "/always-approve off"
            if turning_off and SCENARIO == "fail-off":
                error(frame, "fixture refused /always-approve off")
                continue
            if turning_off and SCENARIO == "hang-off":
                time.sleep(3600)
                continue
            if turning_off and SCENARIO == "callback-off":
                request_write_permission(frame, str(ROOT / "note.txt"))
                continue
            if turning_off and SCENARIO == "malformed-off":
                print("not-json", flush=True)
            if turning_off and SCENARIO in {"tokens-off", "missing-usage-off", "cancelled-off"}:
                result = {"stopReason": "end_turn", "_meta": {"totalTokens": 1}}
                if SCENARIO == "missing-usage-off":
                    del result["_meta"]
                if SCENARIO == "cancelled-off":
                    result = {"stopReason": "cancelled", "_meta": {"totalTokens": 0}}
                reply(frame, result)
                continue
            # What 2.0.6 reports of a command, and what is not that: a model
            # turn has its model and its usage beside the prompt's id.
            unified = {
                "unified": {"promptId": prompt_id(frame)},
                "unified-model-off": {"promptId": prompt_id(frame), "modelId": "grok-4.7"},
                "unified-usage-off": {"promptId": prompt_id(frame), "usage": {"totalTokens": 14}},
                "unified-bare-off": {},
            }.get(SCENARIO)
            if unified is not None and (turning_off or SCENARIO == "unified"):
                asking = turning_off
                reply(frame, {"stopReason": "end_turn", "_meta": unified})
                continue
            asking = turning_off
            yolo_changed("working")
            yolo_changed("idle")
            # As 1.0.52 reports the slash: turn_completed, then a zero-token
            # end_turn. yolo does not move.
            notify("_x.ai/session_notification", {"sessionId": SESSION_ID, "update": {
                "sessionUpdate": "turn_completed", "prompt_id": prompt_id(frame),
                "stop_reason": "end_turn", "elapsed_ms": 7}})
            reply(
                frame,
                {
                    "stopReason": "end_turn",
                    "_meta": {"totalTokens": 0, "modelId": "grok-4.5"},
                },
            )
            continue
        yolo_changed("working")
        begin_prompt(frame, text)
        lowered = text.lower()
        if "hooked command" in lowered:
            pending_hook = 9100 + frame["id"]
            pending_prompt = frame
            send({
                "jsonrpc": "2.0",
                "id": pending_hook,
                "method": "_x.ai/hooks/run",
                "params": {
                    "hookCallbackId": "synchord-pre",
                    "hookEventName": "pre_tool_use",
                    "sessionId": SESSION_ID,
                    "toolName": "run_terminal_command",
                    "toolUseId": "call-hook",
                    "toolInput": {"command": "echo HOOKPROBE"},
                },
            })
            continue
        if asking and "write" in lowered:
            path = str(ROOT / "note.txt")
            request_write_permission(frame, path)
            continue
        if "ls" in lowered:
            log("grok-edits.jsonl", {"applied": True, "kind": "ls"})
        if "long job" in lowered:
            # As Grok 1.0.40 reported it through a loopback models endpoint: a command still running after 15 s moves to the
            # background and the turn ends; when it finishes, its output
            # reaches the tool, the queue runs `task-completed-<id>`, and
            # Grok replies on its own until `turn_completed`.
            notify("session/update", {"sessionId": SESSION_ID, "update": {
                "sessionUpdate": "tool_call", "toolCallId": "call_long", "title": "run_terminal_command",
                "kind": "execute", "status": "in_progress"}})

            def finish_task():
                time.sleep(0.3)
                tool_update("call_long", status="in_progress",
                            content=[{"type": "content", "content": {"type": "text", "text": "LONG-DONE\n"}}])
                begin_task_reply("call_long")
                task_completed("call_long", "sleep 18 && echo LONG-DONE", "LONG-DONE\n")
                notify("session/update", {"sessionId": SESSION_ID, "update": {
                    "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "The slow job finished."}}})
                task_reply_finished("call_long")

            threading.Thread(target=finish_task, daemon=True).start()
        if "held job" in lowered and "start" in lowered:
            # Moved to the background, as Grok titles it then.
            notify("session/update", {"sessionId": SESSION_ID, "update": {
                "sessionUpdate": "tool_call", "toolCallId": "call_held", "title": "run_terminal_command",
                "kind": "execute", "status": "in_progress"}})
            tool_update("call_held", status="completed", title="[bg] sleep 18 && echo HELD-DONE (call_held)")
            background_tasks("call_held", "sleep 18 && echo HELD-DONE", "running")
            held_running = True
        if "held job" in lowered and "wait" in lowered:
            # The command finishes during this turn. Grok queues its reminder
            # behind this prompt and begins it once this prompt is finished,
            # before answering this prompt.
            tool_update("call_held", status="in_progress",
                        content=[{"type": "content", "content": {"type": "text", "text": "HELD-DONE\n"}}])
            task_completed("call_held", "sleep 18 && echo HELD-DONE", "HELD-DONE\n")
            background_tasks("call_held", "sleep 18 && echo HELD-DONE", "completed", ended_at="2026-09-24T11:17:26+00:00")
            held_running = False
            notify("session/update", {"sessionId": SESSION_ID, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Still waiting."}}})
            prompt_finished(frame)
            begin_task_reply("call_held")
            notify("session/update", {"sessionId": SESSION_ID, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "The held job finished."}}})
            time.sleep(0.3)
            finish_prompt(frame, reported=True)
            task_reply_finished("call_held")
            continue
        if "sent by synchord for the lead conversation" in lowered:
            # A head's brief: report on its first line.
            notify("session/update", {"sessionId": SESSION_ID, "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Grok head report: " + text.strip().splitlines()[0]}}})
        if "leave plan" in lowered:
            # The model's own exit_plan_mode.
            notify("session/update", {"sessionId": SESSION_ID,
                                      "update": {"sessionUpdate": "current_mode_update", "currentModeId": "default"}})
        finish_prompt(frame)
    elif method == "_x.ai/task/kill":
        # As 1.0.40 stops a background command (loopback run):
        # the answer, then the reminder Grok answers, the task's end and the
        # list, and the reply Grok begins.
        task_id = params.get("taskId")
        log("grok-kills.jsonl", params)
        if task_id != "call_held" or not held_running:
            reply(frame, {"result": {"taskId": task_id, "outcome": "not_found"}})
            continue
        held_running = False
        reply(frame, {"result": {"taskId": task_id, "outcome": "killed"}})
        begin_task_reply("call_held", "terminated by signal killed")
        task_completed("call_held", "sleep 18 && echo HELD-DONE", "", killed=True)
        background_tasks("call_held", "sleep 18 && echo HELD-DONE", "failed", signal="killed",
                         ended_at="2026-09-24T11:17:23+00:00")
        notify("session/update", {"sessionId": SESSION_ID, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "The held job was stopped."}}})
        task_reply_finished("call_held")
    elif method == "session/cancel":
        if pending_prompt is not None:
            prompt_finished(pending_prompt, "cancelled")
            yolo_changed("idle")
            reply(pending_prompt, {"stopReason": "cancelled", "_meta": {"totalTokens": 0}})
            pending_permission = None
            pending_prompt = None
            pending_path = None
        if "id" in frame:
            reply(frame, {})
    elif method == "session/close":
        log("grok-closed.jsonl", {"sessionId": params.get("sessionId")})
        if "id" in frame:
            reply(frame, {"_meta": {"x.ai/closeOutcome": "closed"}})
    elif "id" in frame:
        reply(frame, {})

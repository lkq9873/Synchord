#!/usr/bin/python3
"""Local Grok Build fixture for its goal and scheduled prompts (C9).

Never reads credentials or calls a model. It answers as Grok 1.0.41 did
through a loopback models endpoint: `/goal` prompts and
`goal_updated`, `/loop` and `_x.ai/scheduled_task_*`,
`_x.ai/scheduler/delete`, `_x.ai/btw`, `_x.ai/rewind/*` as its source
restores files (upstream `036a5d83`), and `_x.ai/interject` as 1.0.46 takes a
message mid-turn, and `/deep-research` as 1.0.46 runs a workflow.
`mcp list` and `_x.ai/mcp/auth_trigger` answer a sign-in the page shows
and does not open. `doctor`, `inspect`, `du` and `worktree gc` answer
the maintenance page; a fix or a cleanup is logged only with `--yes`,
and `gc` without `--dry-run`. What it
keeps outlives the process, as Grok's
session directory does, so a reopened session finds its schedules again.
"""
import base64
import datetime
import json
import os
import re
import sys
import threading
import time
from pathlib import Path

ROOT = Path(os.environ.get("HOME", "."))
STATE = ROOT / "grok-state.json"
SEND_LOCK = threading.Lock()
SESSION_ID = "grok-controls-session"
# The prompt a goal at work holds open until it is stopped.
held = None
# A prompt that works until a message comes (`_x.ai/interject`), and whether
# that message is to arrive after the turn's last safe point.
waiting = None
waiting_late = False
# The sign-in card this process asked, until the page answers it.
pending_elicit = None
pending_server = "probe"
elicit_seq = 0


def load():
    if STATE.exists():
        return json.loads(STATE.read_text(encoding="utf-8"))
    return {"goal": None, "schedules": {}, "scheduled": 0, "points": [], "cwd": str(ROOT)}


state = load()


def save():
    STATE.write_text(json.dumps(state), encoding="utf-8")


def log(name, payload):
    with (ROOT / name).open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(payload) + "\n")


def send(value):
    with SEND_LOCK:
        print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def notify(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def update(kind, **fields):
    notify("_x.ai/session_notification", {"sessionId": SESSION_ID, "update": dict(sessionUpdate=kind, **fields)})


def say(text):
    notify("session/update", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}})


def goal_updated():
    goal = state["goal"]
    if goal is None:
        # As 1.0.41 clears one: every field empty.
        update("goal_updated", goal_id="", objective="", status="cleared", phase="idle",
               tokens_used=0, elapsed_ms=0, total_deliverables=0, completed_deliverables=0)
        return
    update("goal_updated", goal_id="goal-1", objective=goal["objective"], status=goal["status"],
           phase="executing", token_budget=goal["budget"], tokens_used=goal["tokens"],
           elapsed_ms=goal["elapsed"], total_deliverables=0, completed_deliverables=0,
           pause_message=goal.get("pause"), last_event="goal_created")


def set_goal(**fields):
    state["goal"].update(fields)
    save()
    goal_updated()


def scheduled(kind, task_id, **extra):
    fields = {"sessionUpdate": kind, "task_id": task_id}
    if kind != "scheduled_task_deleted":
        prompt, every = state["schedules"][task_id]
        fields.update(prompt=prompt, human_schedule=every,
                      next_fire_at="2026-09-28T10:01:00.186996538+00:00")
    fields.update(extra)
    notify("_x.ai/" + kind, {"sessionId": SESSION_ID, "update": fields})


def prompt_id(frame):
    return f"prompt-{frame['id']}"


def begin(frame, text):
    notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": [],
                                   "runningPromptId": prompt_id(frame), "runningText": text,
                                   "runningKind": "prompt"})


def finish(frame, stop_reason="end_turn"):
    notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": []})
    update("turn_completed", prompt_id=prompt_id(frame), stop_reason=stop_reason)
    reply(frame, {"stopReason": stop_reason,
                  "_meta": {"totalTokens": 0, "modelId": "grok-4.5", "promptId": prompt_id(frame)}})


def workflow(status, revision, phase, states, agents=2):
    """A run's report, whole, as 1.0.46 sends `workflow_updated`."""
    update("workflow_updated", run_id=state["run"], revision=revision, name="deep-research",
           objective=state.get("research", ""), status=status, foreground=False,
           phases=[{"title": title, "state": phase_state} for title, phase_state in
                   zip(["Plan", "Research", "Verify", "Report"], states)],
           current_phase=phase, agents_used=agents, elapsed_ms=500,
           agents=[{"label": "researcher-0", "phase": "Research", "state": "completed", "tokens_used": 12}],
           last_event="workflow_" + status)


def deep_research(frame, query, finishes):
    """`/deep-research`: launched, answered at once, then reported by the
    run; one that finishes ends in a prompt Grok begins with the result.
    Its agent speaks in a session of its own."""
    state["research"] = query
    state["runs"] = state.get("runs", 0) + 1
    state["run"] = f"wf_{state['runs']}"
    save()
    workflow("active", 1, "Plan", ["active", "pending", "pending", "pending"], agents=0)
    say("Deep research 'deep-research' started in the background.")
    finish(frame)
    notify("session/update", {"sessionId": "child-agent-1", "update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "CHILD_WORDS_MUST_NOT_SURFACE"}}})
    notify("_x.ai/queue/changed", {"sessionId": "child-agent-1", "entries": [],
                                   "runningPromptId": "child-prompt", "runningText": "Investigate",
                                   "runningKind": "prompt"})
    workflow("active", 2, "Research", ["done", "active", "pending", "pending"])
    if not finishes:
        return
    workflow("complete", 3, "Research", ["done", "done", "pending", "pending"])
    report = f"workflow-completed-{state['run']}-3"
    notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": [], "runningPromptId": report,
                                   "runningText": "A background workflow stopped. Review the workflow completion reminder, report the result to the user, and take any appropriate next action.",
                                   "runningKind": "prompt"})
    say("Report: the answer is 4.")
    notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": []})
    update("turn_completed", prompt_id=report, stop_reason="end_turn")


def preview_of(text):
    """What Grok's rewind picker shows for a prompt: its first non-empty
    line, one longer than 60 characters cut to 57 and `...`."""
    line = next((line.strip() for line in text.splitlines() if line.strip()), "")
    return line[:57] + "..." if len(line) > 60 else line


def imagine(frame, text):
    """`image_gen`, as 1.0.46 reports it: opened under its name, retitled
    with the prompt, and ended with the image saved in its session folder."""
    prompt = text.rsplit("Prompt: ", 1)[-1].strip()
    call = f"call-image-{frame['id']}"
    notify("session/update", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "tool_call", "toolCallId": call, "title": "image_gen",
        "rawInput": {"prompt": prompt, "aspect_ratio": "auto"}}})
    notify("session/update", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "tool_call_update", "toolCallId": call, "kind": "other",
        "title": f"imagine: {prompt}", "locations": [],
        "rawInput": {"variant": "ImageGen", "prompt": prompt, "aspect_ratio": "auto"}}})
    folder = ROOT / "grok-session" / "images"
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / "1.jpg"
    path.write_bytes(base64.b64decode(PNG))
    notify("session/update", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "tool_call_update", "toolCallId": call, "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": json.dumps(
            {"path": str(path), "filename": "1.jpg", "session_folder": "images",
             "message": f"Image generated and saved to {path}. Do not read or re-display it."})}}],
        "rawOutput": {"type": "ImageGen", "path": str(path), "filename": "1.jpg", "session_folder": "images"}}})
    say(f"Saved to {path}.")
    finish(frame)


PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII="


def rewind_point(preview):
    """A prompt of the model's: a rewind point, without files until it writes one."""
    state["points"].append({"preview": preview, "created_at": "", "before": {}, "after": {}})
    save()
    return state["points"][-1]


def write_file(point, name, content):
    path = Path(state["cwd"]) / name
    if name not in point["before"]:
        point["before"][name] = path.read_text(encoding="utf-8") if path.exists() else None
    if not point["created_at"]:
        point["created_at"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
    path.write_text(content, encoding="utf-8")
    point["after"][name] = content
    save()


def rewind(params):
    target = params.get("targetPromptIndex")
    force = params.get("force") is True
    if params.get("mode") == "conversation_only":
        # The conversation from before that prompt; files left alone.
        if target is None or target >= len(state["points"]):
            return {"success": False, "target_prompt_index": target, "mode": "conversation_only",
                    "reverted_files": [], "clean_files": [], "conflicts": [], "prompt_text": None,
                    "error": f"Cannot rewind to prompt #{target}"}
        text = state["points"][target]["preview"]
        if force:
            del state["points"][target:]
            save()
        return {"success": force, "target_prompt_index": target, "mode": "conversation_only",
                "reverted_files": [], "clean_files": [], "conflicts": [], "prompt_text": f"<user_query>\n{text}\n</user_query>",
                "error": None}
    later = [point for index, point in enumerate(state["points"]) if index >= target]
    # The earliest snapshot of each file, as Grok keeps it.
    files = {}
    for point in later:
        for name, before in point["before"].items():
            files.setdefault(name, before)
    clean, conflicts = [], []
    for name in sorted(files):
        path = Path(state["cwd"]) / name
        current = path.read_text(encoding="utf-8") if path.exists() else None
        after = next(point["after"][name] for point in reversed(state["points"]) if name in point["after"])
        if current == after:
            clean.append(name)
        else:
            kind = "deleted_externally" if current is None else "created_externally" if after is None else "modified_externally"
            conflicts.append({"path": name, "conflict_type": kind})
    result = {"success": False, "target_prompt_index": target, "mode": params.get("mode"),
              "reverted_files": [], "clean_files": clean, "conflicts": conflicts, "prompt_text": None,
              "error": "External modifications detected. Confirm to revert anyway." if conflicts else None}
    if not force:
        return result
    reverted = []
    for name in sorted(files):
        path = Path(state["cwd"]) / name
        if files[name] is None:
            if path.exists():
                path.unlink()
        else:
            path.write_text(files[name], encoding="utf-8")
        reverted.append(name)
    for point in later:
        point.update(created_at="", before={}, after={})
    save()
    return dict(result, success=True, reverted_files=reverted, clean_files=[], error=None)


def work(frame):
    """A goal's round: held open on its first round when the objective says
    so; counting up without a change of state; or done."""
    global held
    goal = state["goal"]
    if "hold" in goal["objective"] and not goal.get("resumed"):
        say("Working toward the goal.")
        set_goal(tokens=5, elapsed=400)
        held = frame
        return
    if "count" in goal["objective"]:
        for tokens in (5, 10, 15):
            set_goal(tokens=tokens, elapsed=goal["elapsed"] + 100)
        say("Counted.")
        finish(frame)
        return
    set_goal(tokens=goal["tokens"] + 12, elapsed=goal["elapsed"] + 900)
    set_goal(status="complete")
    say("Goal complete.")
    finish(frame)


def goal_prompt(frame, argument):
    word = argument.strip().lower()
    goal = state["goal"]
    if word == "pause":
        if goal and goal["status"] == "active":
            set_goal(status="user_paused", pause="Paused by the user.")
            say("Goal paused. Use /goal resume to continue.")
        else:
            say("Goal is already paused." if goal else "No goal is currently set.")
        finish(frame)
    elif word == "resume":
        if not goal:
            say("No goal is currently set.")
            finish(frame)
            return
        set_goal(status="active", pause=None, resumed=True)
        work(frame)
    elif word == "clear":
        state["goal"] = None
        save()
        goal_updated()
        say("Goal cleared.")
        finish(frame)
    else:
        # A trailing `--budget <tokens>` is Grok's own flag.
        match = re.fullmatch(r"(.*?)\s+--budget\s+(\d+)", argument.strip())
        objective, budget = (match.group(1), int(match.group(2))) if match else (argument.strip(), None)
        state["goal"] = {"objective": objective, "status": "active", "budget": budget,
                         "tokens": 0, "elapsed": 0}
        save()
        goal_updated()
        work(frame)


def loop_prompt(frame, argument):
    rewind_point("# /loop -- schedule a recurring prompt")
    interval, _, prompt = argument.strip().partition(" ")
    every = {"60s": "every 1 minute", "5m": "every 5 minutes"}.get(interval, "every " + interval)
    # The model schedules it with its own tool.
    notify("session/update", {"sessionId": SESSION_ID, "update": {
        "sessionUpdate": "tool_call", "toolCallId": f"call-schedule-{frame['id']}",
        "title": "Create scheduled task", "kind": "other", "status": "completed"}})
    state["scheduled"] += 1
    task_id = f"sched-{state['scheduled']}"
    state["schedules"][task_id] = [prompt, every]
    save()
    scheduled("scheduled_task_created", task_id)
    # The first run, a subagent, as `fire_immediately` starts one.
    scheduled("scheduled_task_fired", task_id, subagent_id=f"sub-{task_id}")
    say("Scheduled.")
    finish(frame)


if "--version" in sys.argv:
    print("grok 1.0.41 (fixture) [stable]")
    sys.exit(0)
if len(sys.argv) >= 2 and sys.argv[1] == "models":
    print("* grok-4.5")
    sys.exit(0)
# CLI listings. The ACP session is `agent stdio`. Flags may precede
# `agent` (`--sandbox off`) and sit before `stdio` (`--always-approve`).
words = [arg for arg in sys.argv[1:] if not arg.startswith("-")]
if "agent" not in words:
    if words[:2] == ["mcp", "list"]:
        url = os.environ.get("FIXTURE_MCP_URL", "http://127.0.0.1:9/mcp")
        print(json.dumps([{
            "name": "probe",
            "scope": "user",
            "enabled": True,
            "url": url,
        }]))
    elif words[:1] == ["inspect"]:
        print(json.dumps({
            "hooks": [],
            "projectTrusted": True,
            "grokVersion": "1.0.41",
            "projectInstructions": "SECRET-INSTRUCTIONS",
            "permissions": {"allow": ["SECRET-RULE"]},
            "skills": [{"name": "demo", "body": "SECRET-SKILL"}],
            "agents": [],
            "plugins": [],
            "mcpServers": [{"name": "probe", "headers": {"Authorization": "SECRET-HEADER"}}],
            "configSources": {"layers": [{
                "path": str(ROOT / ".grok" / "config.toml"),
                "body": "SECRET-BODY",
            }]},
            "externalCompat": {"cells": [{
                "vendor": "claude",
                "surface": "skills",
                "enabled": True,
                "source": "default",
                "token": "SECRET-CELL",
            }]},
            "conflicts": [{"key": "compat.claude.skills", "value": "SECRET-CONFLICT"}],
        }))
    elif words[:1] == ["doctor"]:
        if "fix" in words:
            if "--yes" not in sys.argv or "--force" in sys.argv:
                print("usage: grok doctor fix --yes <ID>", file=sys.stderr)
                sys.exit(2)
            ident = next((word for word in words if word not in ("doctor", "fix")), "")
            if not ident:
                print("requires <ID>", file=sys.stderr)
                sys.exit(2)
            log("grok-maint.jsonl", {"kind": "doctor-fix", "argv": sys.argv[1:]})
            print("fixed " + ident)
        elif "--json" in sys.argv:
            print(json.dumps({
                "schemaVersion": "2",
                "findings": [
                    {
                        "id": "clipboard.delivery-unavailable",
                        "disposition": "issue",
                        "message": "Clipboard delivery is unavailable.",
                        "note": "stand-in",
                        "remediation": {"fix": "install a clipboard tool"},
                        "automaticRemediation": {"command": "fixture-fix"},
                    },
                    {
                        "id": "terminal.limited-color",
                        "disposition": "issue",
                        "message": "Color is limited.",
                        "remediation": None,
                        "automaticRemediation": None,
                    },
                ],
            }))
        else:
            print("doctor")
    elif words[:1] == ["du"]:
        cleaning = "--clean" in sys.argv or "--clean-orphaned" in sys.argv
        if cleaning and ("--yes" not in sys.argv or "--force" in sys.argv):
            print("usage: grok du --yes <--clean|--clean-orphaned>", file=sys.stderr)
            sys.exit(2)
        if cleaning:
            log("grok-maint.jsonl", {"kind": "du", "argv": sys.argv[1:]})
            print("cleaned")
        elif "--json" in sys.argv:
            print(json.dumps({
                "schema_version": 3,
                "grok_home": str(ROOT / ".grok"),
                "total_bytes": 1000,
                "volume_available_bytes": 2000,
                "top_level_dirs": [{"name": "docs", "bytes": 1000}],
                "unclassified_reason": "grove daemon is not running",
                "registry": "absent",
                "worktrees": [],
                "permissions": {"secret": "SHOULD-NOT-LEAK"},
            }))
        else:
            print("du")
    elif words[:2] == ["worktree", "gc"]:
        if "--force" in sys.argv:
            print("force refused", file=sys.stderr)
            sys.exit(2)
        if "--dry-run" in sys.argv:
            print("Dry run: no changes made.")
            print("Dead records 0")
        else:
            log("grok-maint.jsonl", {"kind": "gc", "argv": sys.argv[1:]})
            print("gc ran")
    else:
        print("[]")
    sys.exit(0)

for line in sys.stdin:
    frame = json.loads(line)
    if "method" not in frame:
        if pending_elicit is not None and frame.get("id") == pending_elicit:
            result = frame.get("result") if isinstance(frame.get("result"), dict) else {}
            log("grok-elicit.jsonl", {"id": pending_elicit, "action": result.get("action")})
            if result.get("action") == "accept":
                notify("_x.ai/mcp/elicit_complete", {
                    "sessionId": SESSION_ID,
                    "elicitationId": pending_elicit,
                    "serverName": pending_server,
                    "action": "accept",
                })
            pending_elicit = None
        continue
    method = frame["method"]
    params = frame.get("params") or {}
    if method == "initialize":
        reply(frame, {"protocolVersion": 1,
                      "agentCapabilities": {"loadSession": True, "promptCapabilities": {"image": False}},
                      "authMethods": [], "_meta": {"agentVersion": "1.0.41"}})
    elif method == "session/new":
        log("grok-opens.jsonl", {"method": method, "meta": params.get("_meta")})
        state["cwd"] = params.get("cwd") or state["cwd"]
        save()
        reply(frame, {"sessionId": SESSION_ID, "models": {"currentModelId": "grok-4.5", "availableModels": [
            {"modelId": "grok-4.5", "name": "Grok 4.5", "_meta": {
                "reasoningEffort": "low", "reasoningEfforts": [{"value": "low", "label": "Low Effort"}]}}]}})
    elif method == "session/load":
        log("grok-opens.jsonl", {"method": method, "meta": params.get("_meta")})
        # Replayed history, then every schedule restored with the session.
        say("REPLAYED_HISTORY_MUST_NOT_SURFACE")
        for task_id in state["schedules"]:
            scheduled("scheduled_task_created", task_id)
        reply(frame, {"sessionId": SESSION_ID})
    elif method == "_x.ai/commands/list":
        # As 1.0.41 advertises the two.
        reply(frame, {"availableCommands": [
            {"name": "goal", "description": "Set, manage, or check an autonomous goal",
             "input": {"hint": "<objective> [--budget <tokens>] | status | pause | resume | clear"}},
            {"name": "loop", "description": "Run a prompt on a recurring interval",
             "input": {"hint": "[interval] <prompt>"}},
        ]})
    elif method == "session/prompt":
        text = "".join(block.get("text", "") for block in params.get("prompt") or [] if isinstance(block, dict))
        log("grok-prompts.jsonl", {"text": text})
        begin(frame, text)
        command, _, argument = text.strip().partition(" ")
        if command == "/deep-research":
            deep_research(frame, argument, finishes="slow" not in argument)
        elif command == "/workflow" and argument.startswith("stop "):
            # A shell builtin: stopped, said so, no model call.
            workflow("cancelled", 4, "Research", ["done", "active", "pending", "pending"])
            say(f"Stopped workflow {argument.split()[-1]}.")
            finish(frame)
        elif command == "/goal":
            goal_prompt(frame, argument)
        elif command == "/loop":
            loop_prompt(frame, argument)
        elif text.strip() == "spawn a subagent":
            notify("_x.ai/session_notification", {"sessionId": SESSION_ID, "update": {
                "sessionUpdate": "subagent_spawned",
                "child_session_id": "child-probe",
                "parent_session_id": SESSION_ID,
                "subagent_id": "agent-probe",
                "description": "probe child",
                "subagent_type": "probe",
                "model": "grok-4.5",
            }})
            say("Spawned.")
            finish(frame)
        elif text.startswith("Call the image_gen tool immediately"):
            rewind_point(preview_of(text))
            imagine(frame, text)
        elif "wait for a word" in text:
            rewind_point(preview_of(text))
            say("Working.")
            waiting, waiting_late = frame, "late" in text
        elif "plan the work" in text:
            # Grok's to-do tool, as its ACP `plan`; a dropped item is
            # `completed` with `cancelled` in its metadata.
            plan = [{"content": "Read the parser", "priority": "high", "status": "completed"},
                    {"content": "Fix the bug", "priority": "medium", "status": "in_progress"},
                    {"content": "Rewrite it in Go", "priority": "low", "status": "completed",
                     "_meta": {"cancelled": True}}]
            notify("session/update", {"sessionId": SESSION_ID, "update": {"sessionUpdate": "plan", "entries": plan}})
            say("Planned.")
            finish(frame)
            # The turn-end cleanup: what was in progress, shown done.
            plan[1]["status"] = "completed"
            notify("session/update", {"sessionId": SESSION_ID, "update": {"sessionUpdate": "plan", "entries": plan}})
        else:
            point = rewind_point(preview_of(text))
            words = text.split()
            # "write <file> <content>": the model's write tool.
            if len(words) == 3 and words[0] == "write":
                write_file(point, words[1], words[2])
            say("Done.")
            finish(frame)
    elif method == "session/cancel":
        if waiting is not None:
            # Stopping drops a message still held, as Grok does.
            finish(waiting, "cancelled")
            waiting = None
        if held is not None:
            # Stopping a goal's turn pauses the goal.
            set_goal(status="user_paused", pause="Paused by the user.")
            finish(held, "cancelled")
            held = None
    elif method == "_x.ai/interject":
        # As 1.0.46 takes a message mid-turn: echoed, queued, and read at
        # the turn's next safe point; one after the turn's last, or while
        # idle, is a prompt of Grok's own once the turn ends.
        words = params.get("text") or ""
        log("grok-interjections.jsonl", params)
        notify("_x.ai/session/interjection", {"sessionId": SESSION_ID, "text": words,
                                               "interjectionId": params.get("interjectionId")})
        reply(frame, {"result": {"status": "queued"}})
        if waiting is not None and not waiting_late:
            say(f"Heard: {words}")
            finish(waiting)
            waiting = None
        else:
            if waiting is not None:
                say("Done.")
                finish(waiting)
                waiting = None
            fallback = "interject-fallback-1"
            notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": [],
                                           "runningPromptId": fallback, "runningText": words,
                                           "runningKind": "prompt"})
            rewind_point("The user sent a message while you were working:")
            say(f"Late: {words}")
            notify("_x.ai/queue/changed", {"sessionId": SESSION_ID, "entries": []})
            update("turn_completed", prompt_id=fallback, stop_reason="end_turn")
    elif method == "_x.ai/feedback":
        # As 1.0.89 answers: it sends at once, with no confirmation of its
        # own, and refuses when its feedback is turned off.
        log("grok-feedback.jsonl", params)
        if "turned-off" in (params.get("feedback_text") or ""):
            send({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32603, "message": "Internal error",
                  "data": "Feedback is off: [features] feedback is set to false by the GROK_FEEDBACK_ENABLED environment variable."}})
            continue
        reply(frame, {"success": True, "outcome": "submitted"})
    elif method == "_x.ai/btw":
        # One question over the conversation, answered apart from it; Grok
        # remembers nothing between two of them.
        question = params.get("question") or ""
        log("grok-btw.jsonl", {"question": question})
        if "fail" in question:
            send({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32603, "message": "Model overloaded"}})
            continue
        asked = question.rsplit("Now: ", 1)[-1]

        def answer(frame=frame, asked=asked):
            reply(frame, {"result": {"answer": f"Answer to: {asked}"}})

        if "slow" in question:
            threading.Timer(1.0, answer).start()
        else:
            answer()
    elif method == "_x.ai/auth/info":
        # As 1.0.46 answers for an account sign-in; opted out by default.
        reply(frame, {"methodId": "cached_token", "email": "person@example.test", "firstName": "Pat",
                      "teamId": None, "teamBlockedReasons": [],
                      "codingDataRetentionOptOut": state.get("opt_out", True)})
    elif method == "_x.ai/privacy/setCodingDataRetention":
        log("grok-privacy.jsonl", params)
        state["opt_out"] = params.get("codingDataRetentionOptOut")
        save()
        reply(frame, {"codingDataRetentionOptOut": state["opt_out"]})
    elif method == "_x.ai/memory/list" or method == "_x.ai/memory/toggle":
        # Memory as 1.0.46 lists it with `[memory] enabled = true`: legacy
        # notes, and a switch for the conversation.
        log("grok-memory.jsonl", {"method": method, "params": params})
        if method == "_x.ai/memory/toggle":
            state["memory_off"] = not params.get("enabled")
            save()
        note = ROOT / ".grok" / "memory" / "MEMORY.md"
        note.parent.mkdir(parents=True, exist_ok=True)
        note.write_text("## Preferences\n- Tabs.\n", encoding="utf-8")
        listing = {"files": [{"path": str(note), "source": "global", "size_bytes": 22,
                              "modified_epoch_secs": 1791210250}],
                   "enabled": not state.get("memory_off"), "capture_enabled": True, "dream_enabled": True}
        if state.get("memory_off"):
            listing["disabled_reason"] = "session_toggle"
        inbox = ROOT / ".grok" / "memory-v2" / "global" / "observations" / "_inbox"
        notes = sorted(path for path in inbox.glob("*.md") if path.is_file()) if inbox.is_dir() else []
        if notes:
            scope = ROOT / ".grok" / "memory-v2" / "global"
            listing["entries"] = []
            for note in notes:
                text = note.read_text(encoding="utf-8")
                first = next((line for line in text.splitlines() if line.strip()), note.stem)
                listing["entries"].append({
                    "store": {"scope": "global", "repo": ""},
                    "path": f"inbox/{note.stem}",
                    "kind": "inbox",
                    "title": note.stem,
                    "description": first,
                    "content_hash": f"hash-{note.stem}",
                    "size": note.stat().st_size,
                    "updated_at": int(note.stat().st_mtime),
                })
            listing["indexes"] = [{
                "store": {"scope": "global", "repo": ""},
                "index_markdown": (
                    "# Global memory index\n\n"
                    f"> Paths are relative to `{scope}`.\n"
                ),
            }]
        if method == "_x.ai/memory/toggle":
            reply(frame, {"message": "Memory switched.", "enabled": listing["enabled"], "listing": listing})
        else:
            reply(frame, listing)
    elif method == "_x.ai/memory/forget":
        log("grok-memory.jsonl", {"method": method, "params": params})
        store_path = params.get("storePath") or ""
        stem = store_path[len("inbox/"):] if store_path.startswith("inbox/") else ""
        target = ROOT / ".grok" / "memory-v2" / "global" / "observations" / "_inbox" / f"{stem}.md"
        if params.get("expectedContentHash") and stem and "/" not in stem and target.is_file():
            target.unlink()
            reply(frame, {"outcome": "forgotten", "was_already_forgotten": False})
        else:
            reply(frame, {
                "outcome": "rejected",
                "reason": "not_deletable",
                "message": "This file is not part of the memory store.",
            })
    elif method == "_x.ai/rewind/points":
        log("grok-rewinds.jsonl", {"method": method})
        # 2.0.6 goes back in the conversation only: no point has files, and
        # asked to restore them it refuses.
        kept = not (ROOT / "leaves-files").exists()
        reply(frame, {"rewind_points": [
            {"prompt_index": index, "created_at": point["created_at"],
             "num_file_snapshots": len(point["before"]) if kept else 0,
             "has_file_changes": kept and bool(point["before"]),
             "prompt_preview": point["preview"]}
            for index, point in enumerate(state["points"])]})
    elif (method == "_x.ai/rewind/execute" and params.get("mode") == "files_only"
          and (ROOT / "leaves-files").exists()):
        log("grok-rewinds.jsonl", {"method": method, "params": params})
        send({"jsonrpc": "2.0", "id": frame["id"], "error": {
            "code": -32602, "message": "Invalid params",
            "data": "this backend rewinds the conversation only; files stay as they are"}})
    elif method == "_x.ai/rewind/execute":
        log("grok-rewinds.jsonl", {"method": method, "params": params})
        reply(frame, rewind(params))
    elif method == "_x.ai/terminal/background":
        terminal = params.get("terminalId") or ""
        log("grok-background.jsonl", params)
        # An unknown id answers empty and is not a background command.
        # A known id is listed before the empty reply, as 1.0.89 does.
        if terminal and terminal != "no-such":
            update("background_tasks", tasks=[{
                "task_id": terminal, "command": "sleep", "status": "running", "kind": "bash",
            }])
            notify("_x.ai/task_backgrounded", {
                "sessionId": SESSION_ID,
                "update": {"sessionUpdate": "task_backgrounded", "toolCallId": terminal},
            })
            time.sleep(0.05)
        reply(frame, {"result": {}})
    elif method == "_x.ai/subagent/message":
        log("grok-subagent-message.jsonl", params)
        content = params.get("content")
        taken = (
            isinstance(content, list)
            and bool(content)
            and all(
                isinstance(block, dict)
                and block.get("type") == "text"
                and isinstance(block.get("text"), str)
                for block in content
            )
        )
        reply(frame, {"result": {"kind": "accepted" if taken else "rejected"}})
    elif method == "_x.ai/scheduler/delete":
        task_id = params.get("taskId")
        log("grok-deletes.jsonl", params)
        deleted = task_id in state["schedules"]
        if deleted:
            scheduled("scheduled_task_deleted", task_id, reason="deleted")
            del state["schedules"][task_id]
            save()
        reply(frame, {"result": {"taskId": task_id, "deleted": deleted}})
    elif method == "_x.ai/mcp/auth_trigger":
        # 1.0.89 takes snake_case session_id and server_name. The address
        # is the card, not this reply: the page must not open it itself.
        if not params.get("session_id") or not params.get("server_name"):
            send({"jsonrpc": "2.0", "id": frame["id"], "error": {
                "code": -32602,
                "message": "missing field `session_id` or `server_name`",
            }})
            continue
        log("grok-auth.jsonl", {
            "session_id": params.get("session_id"),
            "server_name": params.get("server_name"),
        })
        reply(frame, {})
        elicit_seq += 1
        pending_server = params["server_name"]
        pending_elicit = f"elicit-{elicit_seq}"
        url = os.environ.get("FIXTURE_OAUTH_URL", "http://127.0.0.1:9/authorize")
        send({
            "jsonrpc": "2.0",
            "id": pending_elicit,
            "method": "_x.ai/mcp/elicit",
            "params": {
                "sessionId": params["session_id"],
                "serverName": pending_server,
                "elicitationId": pending_elicit,
                "message": "Sign in to " + pending_server,
                "mode": "url",
                "url": url,
            },
        })
    elif "id" in frame:
        reply(frame, {})

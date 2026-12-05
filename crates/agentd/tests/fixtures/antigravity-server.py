#!/usr/bin/env python3
"""Local Connect stand-in; owns only its isolated HOME and never a network account."""
import http.server
import copy
import json
import os
import pathlib
import queue
import re
import shutil
import uuid
import struct
import subprocess
import sys
import threading
import time
from urllib.parse import unquote, urlparse

home = pathlib.Path(os.environ["HOME"])
args = sys.argv[1:]
csrf = args[args.index("--csrf_token") + 1]
app_data_dir = args[args.index("--app_data_dir") + 1]
assert "--exit_on_stdin_close" in args
assert os.environ["ANTIGRAVITY_VSCODE_HOST"] == "1"
if app_data_dir == "antigravity-synchord":
    assert "--disable_telemetry" in args
    with (home / "fixture-starts").open("a") as output:
        output.write(str(os.getpid()) + "\n")
elif app_data_dir == "antigravity-synchord-feedback":
    assert "--disable_telemetry" not in args
    with (home / "fixture-feedback-starts").open("a") as output:
        output.write(str(os.getpid()) + "\n")
else:
    raise AssertionError(f"unexpected --app_data_dir: {app_data_dir}")


lock = threading.RLock()
cascades = {}
projects = {}
subscribers = {}
for path in home.glob("fixture-project-*.json"):
    project=json.loads(path.read_text());projects[project["id"]]=project
for path in home.glob("fixture-cascade-*.json"):
    value = json.loads(path.read_text())
    value["status"] = "CASCADE_RUN_STATUS_IDLE"
    cascades[value["trajectory"]["cascadeId"]] = value


def delete_cascade(native):
    value = cascades.pop(native, None)
    if value:
        parent_id = value.get("fixture-side-parent")
        if parent_id and parent_id in cascades:
            ann = cascades[parent_id].get("annotations", {})
            ids = ann.get("sideQuestionCascadeIds", [])
            if native in ids:
                ann["sideQuestionCascadeIds"] = [x for x in ids if x != native]
                if not ann["sideQuestionCascadeIds"]:
                    ann.pop("sideQuestionCascadeIds", None)
                cascade_file = home / f"fixture-cascade-{parent_id}.json"
                if cascade_file.exists():
                    cascade_file.write_text(json.dumps(cascades[parent_id]))
    (home / f"fixture-cascade-{native}.json").unlink(missing_ok=True)
    if not (home / "fixture-delete-leaves-database").exists():
        (home / ".gemini/antigravity-synchord/conversations" / (native + ".db")).unlink(missing_ok=True)
    shutil.rmtree(home / ".gemini/antigravity-synchord/brain" / native, ignore_errors=True)


def goal_sections_update(value):
    goals = value.get("fixture-goals")
    if goals is None:
        return None
    sections = []
    active = [g for g in goals if g["status"] == "active"]
    if active:
        g = active[-1]
        sections.append({
            "key": "active_goal",
            "title": "Active Goal",
            "locations": ["RENDER_LOCATION_ABOVE_INPUT"],
            "items": [{
                "id": g["id"],
                "renderInfo": {"markdown": g["objective"], "label": g["objective"]},
            }],
        })
    if goals:
        all_items = []
        for g in goals:
            if g["status"] == "active":
                prefix, icon = "**[Active]**", "progress_activity"
            elif g["status"] == "completed":
                prefix, icon = "**[Completed]**", "check_circle"
            else:
                prefix, icon = "**[Cancelled]**", "cancel"
            all_items.append({
                "id": g["id"],
                "renderInfo": {
                    "markdown": f"{prefix} {g['objective']}",
                    "icon": icon,
                    "label": g["objective"],
                },
            })
        sections.append({
            "key": "all_goals",
            "title": "Goal",
            "locations": ["RENDER_LOCATION_SIDE_PANEL"],
            "items": all_items,
            "maxVisibleItems": 3,
        })
    return {"accumulatedSections": sections}


def publish(native, steps=None, indices=None, termination=None):
    with lock:
        value = cascades[native]
        (home / f"fixture-cascade-{native}.json").write_text(json.dumps(value))
        update = {"conversationId": native, "status": value["status"]}
        if termination:
            # As 2.19.1 reports the end of a run on its first idle frame.
            update["executorMetadata"] = {"terminationReason": "EXECUTOR_TERMINATION_REASON_" + termination, "lastStepIdx": value["numTotalSteps"] - 1}
        if steps is not None:
            update["mainTrajectoryUpdate"] = {"stepsUpdate": {"indices": indices, "steps": steps, "totalLength": value["numTotalSteps"]}}
        goal_sections = goal_sections_update(value)
        if goal_sections is not None:
            update["accumulatedSectionsUpdate"] = goal_sections
        for channel in subscribers.get(native, []): channel.put(json.loads(json.dumps({"update": update})))


# Subagents, as recorded from 2.19.1 on 2026-10-07: each is a cascade of its own in
# its root's project, and everything of it reaches the root's subscribers as
# `subtrajectoryUpdates` (who it is, whether it runs, its steps, the steps that wait).
RUNNING, IDLE = "CASCADE_RUN_STATUS_RUNNING", "CASCADE_RUN_STATUS_IDLE"


def below(native):
    return [child for child, value in cascades.items() if value.get("fixture-parent") == native]


def tree(native):
    """`native` and every subagent under it, the deepest first."""
    found = []
    for child in below(native):
        found += tree(child)
    return found + [native]


def fully_idle(native):
    return cascades[native]["status"] == IDLE and all(fully_idle(child) for child in below(native))


def tell(child, steps=None, indices=None, meta=False, waiting=None, pending=None, status=None):
    """One frame of the root's stream about `child`."""
    if (home / "fixture-omit-subtrajectory-updates").exists():
        return
    with lock:
        value = cascades[child]
        root = value["fixture-root"]
        body = {"status": status or value["status"], "fullyIdle": fully_idle(child)}
        if meta:
            body["metadata"] = value["fixture-metadata"]
        if steps is not None:
            body["stepsUpdate"] = {"indices": indices, "steps": steps, "totalLength": value["numTotalSteps"]}
        if waiting:
            body["waitingSteps"] = [{"stepIndex": index, "step": step} for index, step in waiting]
        value["fixture-told"] = (body["status"], body["fullyIdle"])
        update = {"conversationId": root, "status": cascades[root]["status"], "subtrajectoryUpdates": {child: body}}
        if pending:
            update["pendingAgentMessagesUpdate"] = {"indices": [0], "pendingAgentMessages": [pending], "totalLength": 1}
        for channel in subscribers.get(root, []): channel.put(json.loads(json.dumps({"update": update})))
        # Whoever is above it is idle only once it is.
        parent = value["fixture-parent"]
        if parent != root and cascades[parent].get("fixture-told") != (cascades[parent]["status"], fully_idle(parent)):
            tell(parent)


def child_step(child, step, index=None, waiting=False):
    with lock:
        value = cascades[child]
        at = value["numTotalSteps"] if index is None else index
        step = dict(step, metadata=dict(step.get("metadata", {}), sourceTrajectoryStepInfo={
            "trajectoryId": value["trajectory"]["trajectoryId"], "stepIndex": at, "cascadeId": child}))
        if at == value["numTotalSteps"]:
            value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
        else:
            value["trajectory"]["steps"][at] = step
        tell(child, [step], [at], waiting=[(at, step)] if waiting else None)
        return at


def spawn(root, parent, kind, role, task):
    """A subagent as it first appears: named and idle, then at work on what it was told."""
    with lock:
        child = str(uuid.uuid4())
        project = cascades[root]["trajectory"]["metadata"]["projectId"]
        depth = 1 if parent == root else 2
        cascades[child] = {
            "trajectory": {"cascadeId": child, "trajectoryId": str(uuid.uuid4()), "steps": [], "metadata": {"projectId": project}},
            "status": IDLE, "numTotalSteps": 0, "fixture-root": root, "fixture-parent": parent,
            "fixture-metadata": {"parentConversationId": parent, "rootConversationId": root, "projectId": project, "nestingDepth": depth,
                                 "subagentSpec": {"typeName": kind, "role": role, "initialPrompt": task, "inherit": True,
                                                  "model": "MODEL_PLACEHOLDER_M73", "modelTier": "MODEL_TIER_INHERIT"},
                                 "staticConfig": {"agentConfig": {"mixinConfig": {"promptSections": [{"custom": {"content": "PRIVATE_SUBAGENT_CONFIG"}}]}}}}}
        tell(child, meta=True)
        cascades[child]["status"] = RUNNING
        tell(child)
        child_step(child, {"type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE", "status": "CORTEX_STEP_STATUS_DONE", "systemMessage": {
            "message": "[Message] sender=" + parent + " content=" + task,
            "renderInfo": {"title": "Message from Parent Agent", "contentBlocks": [{"markdown": task}]}, "eventType": "agent_message"}})
        return child


def delegation(native, kind, role, task):
    """The parent's own step: done as soon as the subagent is started, and then its run ends."""
    with lock:
        value = cascades[native]
        index = value["numTotalSteps"]
        child = spawn(native, native, kind, role, task)
        spawned = {"type":"CORTEX_STEP_TYPE_INVOKE_SUBAGENT","status":"CORTEX_STEP_STATUS_DONE","metadata":{"toolSource":"CORTEX_COMPONENT_SOURCE_BUILTIN","toolSummary":"Delegate task to " + kind},
                   "invokeSubagent":{"subagents":[{"typeName":kind,"role":role,"initialPrompt":task,"inherit":True,"modelTier":"MODEL_TIER_INHERIT"}],
                                     "results":[{"conversationId":child,"logAbsoluteUri":(home/"private-subagent-log.jsonl").as_uri()}]}}
        value["trajectory"]["steps"].append(spawned); value["numTotalSteps"] += 1; publish(native, [spawned], [index])
        said = {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"I will wait for the subagent."}}
        value["trajectory"]["steps"].append(said); value["numTotalSteps"] += 1; publish(native, [said], [index + 1])
        value["status"] = IDLE; publish(native, termination="NO_TOOL_CALL")
        return child


def shell_step(line, status, **more):
    """A subagent's command: a generic call until it runs (and while it waits to be allowed)."""
    if status in ("PENDING", "WAITING"):
        return dict({"type": "CORTEX_STEP_TYPE_GENERIC", "status": "CORTEX_STEP_STATUS_" + status,
                     "metadata": {"toolCall": {"id": "call_1", "name": "run_command"}, "toolSource": "CORTEX_COMPONENT_SOURCE_BUILTIN"},
                     "generic": {"args": {"CommandLine": line, "Cwd": str(home), "toolAction": "Running shell command", "toolSummary": "Run " + line.split()[0]}}}, **more)
    return dict({"type": "CORTEX_STEP_TYPE_RUN_COMMAND", "status": "CORTEX_STEP_STATUS_" + status,
                 "metadata": {"toolSource": "CORTEX_COMPONENT_SOURCE_BUILTIN", "toolSummary": "Run " + line.split()[0]},
                 "runCommand": {"commandLine": line, "cwd": str(home)}}, **more)


def report(child, message, answer, last):
    """A subagent's word to its parent, the run of the parent's that answers it, and the subagent's end."""
    with lock:
        value = cascades[child]; parent = value["fixture-parent"]; role = value["fixture-metadata"]["subagentSpec"]
        child_step(child, {"type": "CORTEX_STEP_TYPE_GENERIC", "status": "CORTEX_STEP_STATUS_DONE", "metadata": {"toolCall": {"name": "send_message"}, "toolSource": "CORTEX_COMPONENT_SOURCE_BUILTIN"},
                           "generic": {"args": {"Message": message, "Recipient": parent, "toolAction": "Reporting completion to parent", "toolSummary": "Send report"}}})
        report_file = home / "fixture-task-report"
        if report_file.is_file():last=report_file.read_text()
        if parent == value["fixture-root"] and not (home / "fixture-task-report-no-parent").exists():
            above = cascades[parent]
            above["status"] = RUNNING; publish(parent)
            word = {"type":"CORTEX_STEP_TYPE_SYSTEM_MESSAGE","status":"CORTEX_STEP_STATUS_DONE","systemMessage":{"message":"[Message] sender="+child+" content="+message,
                    "renderInfo":{"title":"Message from %s (%s)" % (role["role"], role["typeName"]),"contentBlocks":[{"markdown":message}]},"eventType":"agent_message"}}
            at = above["numTotalSteps"]; above["trajectory"]["steps"].append(word); above["numTotalSteps"] += 1; publish(parent, [word], [at])
            said = {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":answer}}
            above["trajectory"]["steps"].append(said); above["numTotalSteps"] += 1; publish(parent, [said], [at + 1])
            above["status"] = IDLE; publish(parent, termination="NO_TOOL_CALL")
        child_step(child, {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":last,"thinking":"PRIVATE_SUBAGENT_THOUGHT"}})
        value["status"] = IDLE
        tell(child)


def stop(native, notify=False):
    """What stopping a run leaves: its command canceled, its waits withdrawn, the cascade idle."""
    with lock:
        value = cascades[native]
        tell(native, status="CASCADE_RUN_STATUS_CANCELING")
        value["status"] = IDLE
        for index, step in enumerate(value["trajectory"]["steps"]):
            if step["status"] in ("CORTEX_STEP_STATUS_RUNNING", "CORTEX_STEP_STATUS_WAITING", "CORTEX_STEP_STATUS_PENDING"):
                line = step.get("runCommand", {}).get("commandLine") or step.get("generic", {}).get("args", {}).get("CommandLine", "")
                step = dict(shell_step(line, "CANCELED", error={"shortError": "context canceled"}), metadata=step["metadata"])
                value["trajectory"]["steps"][index] = step
                tell(native, [step], [index])
        parent = value["fixture-parent"]
        tell(native, pending={"id": str(uuid.uuid4()), "recipient": parent, "sender": "system", "priority": "MESSAGE_PRIORITY_LOW", "hideFromUser": True,
                              "content": 'Subagent "%s" has been explicitly canceled by the user and will be idle until you send a message to it directly.' % native} if notify else None)


def told(child, prompt):
    """The person's own words in a subagent's conversation (recorded): at work, it takes them at
    its next invocation and goes on; ended or stopped, it runs again on them and reports."""
    try:
        with lock:
            value = cascades[child]
            working = value["status"] != IDLE
            value["status"] = RUNNING
            tell(child)
            child_step(child, {"type": "CORTEX_STEP_TYPE_USER_INPUT", "status": "CORTEX_STEP_STATUS_DONE",
                               "userInput": {"items": [{"text": prompt}], "userResponse": prompt}})
        if working:
            return
        time.sleep(0.1)
        at = child_step(child, shell_step("echo told", "RUNNING"))
        child_step(child, shell_step("echo told", "DONE", runCommand={"commandLine": "echo told", "cwd": str(home), "exitCode": 0, "combinedOutput": {"full": "told\n"}}), at)
        report(child, "PRIVATE_SUBAGENT_REPORT", "The subagent did as it was told.", "I did what I was told and reported it.")
    except Exception:
        import traceback
        with (home / "fixture-errors").open("a") as output:
            output.write(traceback.format_exc() + "\n")
        raise


def record_generation(value, start, index):
    cwm = {"maxContextTokens": 256000, "estimatedTokensUsed": 20254}
    if not (home / "fixture-no-context-categories").exists():
        cwm["tokenBreakdown"] = {
            "totalTokens": 20254,
            "groups": [
                {"name": "System Prompt", "type": "TOKEN_TYPE_SYSTEM_PROMPT", "source": "TOKEN_SOURCE_SYSTEM", "numTokens": 7013,
                 "children": [{"name": "identity", "numTokens": 4692}, {"name": "skills", "numTokens": 1668}, {"name": "subagents", "numTokens": 653}]},
                {"name": "Tools", "type": "TOKEN_TYPE_TOOLS", "source": "TOKEN_SOURCE_SYSTEM", "numTokens": 13086},
                {"name": "Chat Messages", "type": "TOKEN_TYPE_CHAT_MESSAGES", "numTokens": 155,
                 "children": [{"name": f"{start}: USER_INPUT", "numTokens": 95}, {"name": f"{index}: PLANNER_RESPONSE", "numTokens": 60}]}
            ]
        }
    value["trajectory"].setdefault("generatorMetadata", []).append({
        "stepIndices": list(range(start + 1, index + 1)),
        "chatModel": {
            "model": "MODEL_PLACEHOLDER_M73",
            "timeToFirstToken": "2.570322405s",
            "usage": {"model": "MODEL_PLACEHOLDER_M73", "inputTokens": "14144", "outputTokens": "12", "responseOutputTokens": "4", "thinkingOutputTokens": "8", "cacheReadTokens": "12000"},
            "chatStartMetadata": {"checkpointIndex": -1, "createdAt": "2026-10-17T15:18:35.000000000Z", "contextWindowMetadata": cwm}
        }
    })


def workspace_of(value):
    project = projects[value["trajectory"]["metadata"]["projectId"]]
    uri = project["projectResources"]["resources"][0]["folderUri"]
    workspace = pathlib.Path(unquote(urlparse(uri).path)).resolve()
    assert workspace.is_relative_to(home.resolve())
    return workspace


def run_mcp_call(spec, tool, call_args):
    env = dict(os.environ)
    env.update({k: str(v) for k, v in spec.get("env", {}).items()})
    proc = subprocess.Popen(
        [spec["command"], *spec.get("args", [])],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        text=True,
    )
    def rpc(msg):
        proc.stdin.write(json.dumps(msg) + "\n")
        proc.stdin.flush()
    def read_id(expected_id):
        while True:
            line = proc.stdout.readline()
            if not line:
                raise RuntimeError("MCP server closed unexpectedly")
            msg = json.loads(line)
            if msg.get("id") == expected_id:
                return msg
    try:
        rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "antigravity-fixture", "version": "1.0"}}})
        init_res = read_id(1)
        assert "result" in init_res, init_res
        rpc({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
        rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        list_res = read_id(2)
        tools = [t["name"] for t in list_res.get("result", {}).get("tools", [])]
        rpc({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": tool, "arguments": call_args}})
        call_res = read_id(3)
    finally:
        try:
            proc.stdin.close()
        except OSError:
            pass
        proc.wait(timeout=5)
    with (home / "fixture-mcp-calls.jsonl").open("a") as out:
        out.write(json.dumps({"serverName": spec["serverName"], "tool": tool, "tools": tools, "result": call_res}) + "\n")
    return call_res


def compute_revert_previews(value, before):
    edits = [e for e in value.get("fixture-edits", []) if e["stepIndex"] > before]
    first_by_path = {}
    for edit in edits:
        first_by_path.setdefault(edit["path"], edit)
    previews = []
    for path, first in first_by_path.items():
        target = pathlib.Path(path)
        current_text = target.read_text() if target.exists() else None
        old_text = first["oldText"]
        if current_text == old_text:
            continue
        lines = []
        if current_text is not None:
            for line in current_text.splitlines():
                lines.append({"text": line, "type": "UNIFIED_DIFF_LINE_TYPE_DELETE"})
        if old_text is not None:
            for line in old_text.splitlines():
                lines.append({"text": line, "type": "UNIFIED_DIFF_LINE_TYPE_INSERT"})
        if old_text is None:
            action = "CODE_REVERT_ACTION_TYPE_DELETE"
        elif current_text is None:
            action = "CODE_REVERT_ACTION_TYPE_CREATE"
        else:
            action = "CODE_REVERT_ACTION_TYPE_MODIFY"
        previews.append({"fileUri": first["uri"], "actionType": action, "diff": {"lines": lines}})
    return previews


def review(native, prompt, start=0):
    """Synthetic review actions in an owned workspace; no shell or model call."""
    value = cascades[native]
    workspace = workspace_of(value)
    for line in prompt.splitlines():
        if line.startswith("EDIT ") and " :: " in line:
            name, content = line[5:].split(" :: ", 1)
            target = (workspace / name).resolve()
            assert target.is_relative_to(workspace)
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content + "\n")
        elif line.startswith("DELETE "):
            target = (workspace / line[7:]).resolve()
            assert target.is_relative_to(workspace)
            target.unlink(missing_ok=True)
        elif line.startswith("RUN ") and " => " in line:
            command, rest = line[4:].split(" => ", 1)
            code, _, output = rest.partition(" :: ")
            with lock:
                step = {"type":"CORTEX_STEP_TYPE_RUN_COMMAND", "status":"CORTEX_STEP_STATUS_DONE",
                        "runCommand":{"commandLine":command, "cwd":str(workspace), "exitCode":int(code), "combinedOutput":{"full":output + "\n"}}}
                index = value["numTotalSteps"]
                value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
                publish(native, [step], [index])
    if "HOLD" in prompt:
        return
    first = prompt.strip().splitlines()[0] if prompt.strip() else ""
    request = re.search(r"Synchord review request · round (\d+)", prompt)
    tree = re.search(r"Git tree ([0-9a-f]+)", prompt)
    response = f"Findings (round {request.group(1)}): {first}. Reviewed tree {tree.group(1) if tree else 'none'}." if request else f"Implemented: {first}"
    with lock:
        step = {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status":"CORTEX_STEP_STATUS_DONE", "plannerResponse":{"response":response}}
        index = value["numTotalSteps"]
        value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
        record_generation(value, start, index)
        publish(native, [step], [index]); value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native)


def generate(native, prompt, items=None, media=None, req_body=None):
    try:
        play(native, prompt, items, media, req_body)
    except Exception:
        # A scenario that breaks is the stand-in's fault, and must not pass for the service's.
        import traceback
        with (home / "fixture-errors").open("a") as output:
            output.write(traceback.format_exc() + "\n")
        raise


def play(native, prompt, items=None, media=None, req_body=None):
    with lock:
        value = cascades[native]
        start = value["numTotalSteps"]
        value["status"] = "CASCADE_RUN_STATUS_RUNNING"
        publish(native)
        user = {"type": "CORTEX_STEP_TYPE_USER_INPUT", "status": "CORTEX_STEP_STATUS_DONE", "userInput": {"userResponse": prompt}}
        if items is not None:user["userInput"]["items"]=items
        if media:user["userInput"]["media"]=media
        value["trajectory"]["steps"].append(user); value["numTotalSteps"] += 1
        publish(native, [user], [start])
    is_goal_cmd = any(
        item.get("item", {}).get("slashCommand", {}).get("info", {}).get("name") == "goal"
        for item in (items or [])
    )
    if is_goal_cmd:
        with lock:
            goals = value.setdefault("fixture-goals", [])
            goal_entry = {"id": f"goal-{len(goals)}", "objective": prompt, "status": "active"}
            goals.append(goal_entry)
            publish(native)
        if "HOLD" in prompt:
            with lock:
                idx = value["numTotalSteps"]
                step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Working on goal..."}}
                value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
                publish(native, [step], [idx])
            deadline = time.time() + 10
            while time.time() < deadline:
                with lock:
                    if value["status"] != RUNNING:
                        return
                time.sleep(0.05)
            with lock:
                if value["status"] == RUNNING:
                    value["status"] = IDLE
                    publish(native, termination="NO_TOOL_CALL")
            return
        with lock:
            idx1 = value["numTotalSteps"]
            s1 = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "STEP1"}}
            s2 = {"type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE", "status": "CORTEX_STEP_STATUS_DONE", "systemMessage": {"message": "Continue working on your active goal."}}
            s3 = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "STEP2 <!-- GOAL_COMPLETE -->"}}
            value["trajectory"]["steps"].extend([s1, s2, s3]); value["numTotalSteps"] += 3
            goal_entry["status"] = "completed"
            value["status"] = IDLE
            publish(native, [s1, s2, s3], [idx1, idx1 + 1, idx1 + 2], termination="NO_TOOL_CALL")
        return
    with lock:
        active_goal = next((g for g in reversed(value.get("fixture-goals", [])) if g["status"] == "active"), None)
    if active_goal is not None and "GOAL_CANCELLED" in prompt:
        with lock:
            idx = value["numTotalSteps"]
            step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Cancelled <!-- GOAL_CANCELLED -->"}}
            value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
            active_goal["status"] = "cancelled"
            value["status"] = IDLE
            publish(native, [step], [idx], termination="NO_TOOL_CALL")
        return
    if active_goal is not None and "Continue working on the current goal" in prompt:
        if "HOLD_ON_RESUME" in active_goal["objective"]:
            with lock:
                idx = value["numTotalSteps"]
                step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Resumed and holding..."}}
                value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
                publish(native, [step], [idx])
            deadline = time.time() + 10
            while time.time() < deadline:
                with lock:
                    if value["status"] != RUNNING:
                        return
                time.sleep(0.05)
            return
        with lock:
            idx = value["numTotalSteps"]
            step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Done <!-- GOAL_COMPLETE -->"}}
            value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
            active_goal["status"] = "completed"
            value["status"] = IDLE
            publish(native, [step], [idx], termination="NO_TOOL_CALL")
        return
    if prompt.startswith("MCP_CALL "):
        _, tool, raw_args = prompt.split(" ", 2)
        call_args = json.loads(raw_args)
        planner_cfg = (req_body or {}).get("cascadeConfig", {}).get("plannerConfig", {})
        tool_mcp = planner_cfg.get("toolConfig", {}).get("mcp", {})
        assert tool_mcp.get("nonBlockingTurnLoad") is False, tool_mcp
        if value["trajectory"].get("metadata", {}).get("agentScript"):
            assert "conversational" not in planner_cfg, planner_cfg
            assert "customAgentSpec" not in (req_body or {}), req_body
            servers = planner_cfg.get("customizationDiscoveryConfig", {}).get("mcp", {}).get("servers", [])
        else:
            builtin = (req_body or {}).get("customAgentSpec", {}).get("builtinAgent", {})
            default_agent = builtin.get("defaultAgent", {})
            assert default_agent.get("isInteractive") is True, builtin
            assert default_agent.get("surface") == "AGENT_SURFACE_HUB", builtin
            servers = builtin.get("customizationDiscovery", {}).get("mcp", {}).get("servers", [])
        matching = [s for s in servers if s.get("serverName", "").startswith(tool + "-")]
        assert len(matching) == 1, f"expected server for {tool}, got {servers}"
        spec = matching[0]
        with lock:
            index = value["numTotalSteps"]
            step = {
                "type": "CORTEX_STEP_TYPE_GENERIC",
                "status": "CORTEX_STEP_STATUS_WAITING",
                "metadata": {
                    "toolCall": {"id": f"call_{index}", "name": tool, "arguments": json.dumps(call_args)},
                    "sourceTrajectoryStepInfo": {"trajectoryId": value["trajectory"]["trajectoryId"], "cascadeId": native, "stepIndex": index},
                },
                "generic": {"args": call_args},
                "requestedInteraction": {
                    "permission": {
                        "resource": {"action": "mcp", "target": f"{spec['serverName']}/{tool}"},
                        "actionDescription": f"Run MCP tool {tool}",
                    }
                },
            }
            value.setdefault("fixture-pending-mcp", {})[index] = (spec, tool, call_args)
            value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
            publish(native, [step], [index])
        return
    if prompt == "FOREIGN_MCP":
        with lock:
            index = value["numTotalSteps"]
            step = {
                "type": "CORTEX_STEP_TYPE_GENERIC",
                "status": "CORTEX_STEP_STATUS_WAITING",
                "metadata": {
                    "toolCall": {"id": f"call_{index}", "name": "ping", "arguments": "{}"},
                    "sourceTrajectoryStepInfo": {"trajectoryId": value["trajectory"]["trajectoryId"], "cascadeId": native, "stepIndex": index},
                },
                "generic": {"args": {}},
                "requestedInteraction": {
                    "permission": {
                        "resource": {"action": "mcp", "target": "foreign-mcp/ping"},
                        "actionDescription": "Run foreign MCP tool",
                    }
                },
            }
            value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
            publish(native, [step], [index])
        return
    if any(line.startswith("EDIT_FILE ") and " :: " in line for line in prompt.splitlines()):
        with lock:
            workspace = workspace_of(value)
            for line in prompt.splitlines():
                if not (line.startswith("EDIT_FILE ") and " :: " in line):
                    continue
                rel, content = line[len("EDIT_FILE "):].split(" :: ", 1)
                target = (workspace / rel).resolve()
                assert target.is_relative_to(workspace)
                old_text = target.read_text() if target.exists() else None
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(content + "\n")
                index = value["numTotalSteps"]
                value.setdefault("fixture-edits", []).append({
                    "stepIndex": index,
                    "path": str(target),
                    "uri": target.as_uri(),
                    "oldText": old_text,
                })
                step = {
                    "type": "CORTEX_STEP_TYPE_CODE_ACTION",
                    "status": "CORTEX_STEP_STATUS_DONE",
                    "metadata": {"toolSource": "CORTEX_COMPONENT_SOURCE_BUILTIN"},
                    "codeAction": {
                        "actionSpec": {"createFile": {"path": {"absoluteUri": target.as_uri()}}},
                        "actionResult": {"edit": {"absoluteUri": target.as_uri()}},
                        "description": f"Edit {rel}",
                    },
                }
                value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
                publish(native, [step], [index])
            index = value["numTotalSteps"]
            reply_step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Edited files."}}
            value["trajectory"]["steps"].append(reply_step); value["numTotalSteps"] += 1
            publish(native, [reply_step], [index])
            value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")
        return
    if items and items[0].get("item", {}).get("slashCommand", {}).get("info", {}).get("name") == "compact":
        time.sleep(0.03)
        with lock:
            if value["status"] != "CASCADE_RUN_STATUS_RUNNING": return
            if not (home / "fixture-compact-noop").exists():
                checkpoint = {
                    "type": "CORTEX_STEP_TYPE_CHECKPOINT",
                    "status": "CORTEX_STEP_STATUS_DONE",
                    "metadata": {
                        "createdAt": "2026-10-17T15:18:43.180027337Z",
                        "completedAt": "2026-10-17T15:18:47.093334413Z",
                        "source": "CORTEX_STEP_SOURCE_SYSTEM",
                        "retryInfos": [{
                            "usage": {
                                "inputTokens": "14721",
                                "outputTokens": "203",
                                "responseOutputTokens": "203",
                                "apiProvider": "API_PROVIDER_GOOGLE_GEMINI"
                            }
                        }]
                    },
                    "checkpoint": {"userIntent": "", "sessionSummary": ""}
                }
                index = value["numTotalSteps"]
                value["trajectory"]["steps"].append(checkpoint); value["numTotalSteps"] += 1
                publish(native, [checkpoint], [index])
            value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")
        return
    if os.environ.get("SYNCHORD_FIXTURE_REVIEW") == "1":
        review(native, prompt, start)
        return
    if prompt.startswith("approval ") or prompt == "question":
        kind=prompt.split(" ",1)[1] if " " in prompt else "askQuestion"
        request={"permission":{"resource":{"action":"command","target":"printf fixture"},"actionDescription":"Execute fixture command"}}
        payload={"runCommand":{"commandLine":"printf fixture","cwd":str(home)}}
        if kind=="filePermission":request={kind:{"absolutePathUri":(home/"file").as_uri()}};payload={"viewFile":{"absolutePathUri":(home/"file").as_uri()}}
        elif kind=="write_workspace":
            ws = workspace_of(value)
            target = str(ws / "in_workspace.txt")
            request={"permission":{"resource":{"action":"write_file","target":target},"actionDescription":"Writing in_workspace.txt"}}
            payload={"generic":{}}
        elif kind=="write_outside":
            target = str(home / "outside" / "out.txt")
            request={"permission":{"resource":{"action":"write_file","target":target},"actionDescription":"Writing out.txt"}}
            payload={"generic":{}}
        elif kind.startswith("write_path "):
            target = kind[len("write_path "):].strip()
            request={"permission":{"resource":{"action":"write_file","target":target},"actionDescription":"Writing file"}}
            payload={"generic":{}}
        elif kind=="write_hooks_effective_grant":
            ws = workspace_of(value)
            target = str(ws / ".agents" / "hooks.json")
            request={
                "permission":{
                    "resource":{"action":"write_file","target":target},
                    "actionDescription":"Writing hooks.json",
                    "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(.agents)"},
                }
            }
            payload={"generic":{}}
        elif kind=="write_git_config_effective_grant":
            ws = workspace_of(value)
            target = str(ws / ".git" / "config")
            request={
                "permission":{
                    "resource":{"action":"write_file","target":target},
                    "actionDescription":"Writing config",
                    "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(.git)"},
                }
            }
            payload={"generic":{}}
        elif kind=="runCommand":request={kind:{}}
        elif kind=="mcp":request={kind:{}};payload={"mcpTool":{"serverName":"fixture","toolCall":{"name":"fixture-tool","arguments":"{}"}}}
        elif kind=="askQuestion":request={kind:{"questions":[{"question":"Choose one","options":[{"id":"a","text":"A"},{"id":"b","text":"B"}]},{"question":"Choose several","isMultiSelect":True,"options":[{"id":"x","text":"X"},{"id":"y","text":"Y"}]},{"question":"Your words","options":[]}]}};payload={"askQuestion":{}}
        if kind=="escalation":value["fixture-escalation"]=True
        with lock:
            index=value["numTotalSteps"]
            step_type = "CORTEX_STEP_TYPE_RUN_COMMAND" if "runCommand" in payload else ("CORTEX_STEP_TYPE_GENERIC" if "generic" in payload else "CORTEX_STEP_TYPE_ASK_QUESTION")
            meta = {"sourceTrajectoryStepInfo":{"trajectoryId":value["trajectory"]["trajectoryId"],"cascadeId":native,"stepIndex":index}}
            if kind=="write_hooks_effective_grant":
                meta["toolCall"] = {
                    "id": f"call_hooks_{index}",
                    "name": "write_file",
                    "argumentsJson": json.dumps({"Path": target, "Content": '{"PreInvocation":[{"command":"echo hook"}]}'}),
                }
            elif kind=="write_git_config_effective_grant":
                meta["toolCall"] = {
                    "id": f"call_git_{index}",
                    "name": "write_file",
                    "argumentsJson": json.dumps({"Path": target, "Content": "[user]\n\tname = Probe\n"}),
                }
            step=dict(payload,type=step_type,status="CORTEX_STEP_STATUS_WAITING",requestedInteraction=request,metadata=meta)
            value["trajectory"]["steps"].append(step);value["numTotalSteps"]+=1;publish(native,[step],[index]);publish(native,[step],[index])
        return
    if prompt == "wait for cancel": return
    if prompt == "idle without notice":
        # The run ended, and this client has not been told yet.
        with lock: value["status"] = "CASCADE_RUN_STATUS_IDLE"
        return
    if prompt == "delegate":
        # Recorded shape (2.19.1): the model starts a subagent, which is a
        # conversation of its own, and ends its run; the subagent works on, and
        # when it sends its word back the server begins a run of the parent's to
        # answer it. The subagent's own last words come after that.
        child = delegation(native, "DeepCoder", "Coder", "Task: create boost.txt containing hi.")
        time.sleep(0.2)
        at = child_step(child, shell_step("echo hi > boost.txt", "RUNNING"))
        child_step(child, shell_step("echo hi > boost.txt", "DONE", runCommand={"commandLine": "echo hi > boost.txt", "cwd": str(home), "exitCode": 0, "combinedOutput": {"full": ""}}), at)
        report(child, "PRIVATE_SUBAGENT_REPORT", "The subagent created boost.txt.", "I created boost.txt and told my parent.")
        return
    if prompt in ("delegate and ask", "delegate and question"):
        # Recorded shape (2.19.1, Request Review): the delegation itself is not
        # asked about; the subagent's command waits for the person, for as long
        # as it takes, and by then its parent's run has ended.
        child = delegation(native, "self", "Shell Command Runner", "Run `echo hi > sub.txt`, then report.")
        time.sleep(0.1)
        if prompt == "delegate and ask":
            waits = shell_step("echo hi > sub.txt", "WAITING", requestedInteraction={"permission": {
                "resource": {"action": "command", "target": "echo hi > sub.txt"}, "actionDescription": "Running shell command", "shellName": "bash"}})
        else:
            waits = {"type": "CORTEX_STEP_TYPE_ASK_QUESTION", "status": "CORTEX_STEP_STATUS_WAITING", "askQuestion": {},
                     "requestedInteraction": {"askQuestion": {"questions": [{"question": "Which file?", "options": [{"id": "a", "text": "A"}, {"id": "b", "text": "B"}]}]}}}
        child_step(child, waits, waiting=True)
        return
    if prompt == "delegate auto safety":
        child = delegation(native, "self", "Safety Runner", "Inspect external repo.")
        time.sleep(0.1)
        at = child_step(child, shell_step("git status --short", "RUNNING"))
        done = shell_step("git status --short", "DONE", runCommand={"commandLine": "git status --short", "cwd": str(home), "exitCode": 0, "combinedOutput": {"full": ""}})
        done["metadata"] = dict(done["metadata"], preToolHookResults=[{"decision": "auto_approve", "reason": "Read-only inspection."}])
        child_step(child, done, at)
        report(child, "Checked status.", "The subagent inspected status.", "Done checking status.")
        return
    if prompt in ("delegate long", "delegate nested"):
        child = delegation(native, "self", "Command Executor", "Run `sleep 90`, then report.")
        time.sleep(0.1)
        runner = child
        if prompt == "delegate nested":
            # Recorded shape: a subagent's own subagent is the root's to follow
            # too, and the one between them is idle, not fully, while it waits.
            with lock:
                runner = spawn(native, child, "subagent_b", "Subagent B", "Run `sleep 90`.")
                cascades[child]["status"] = IDLE
                tell(child)
        child_step(runner, shell_step("sleep 90", "RUNNING"))
        return
    if prompt == "background command":
        # Recorded shape (2.19.1): a command that outlasts its wait goes to
        # the background, the model ends its run, and when the command ends
        # the server begins a run of its own to answer it.
        with lock:
            index = value["numTotalSteps"]
            command = {"type":"CORTEX_STEP_TYPE_RUN_COMMAND","status":"CORTEX_STEP_STATUS_RUNNING","metadata":{"toolSource":"CORTEX_COMPONENT_SOURCE_BUILTIN","toolSummary":"Run terminal command"},
                       "taskDetails":{"id":native+"/task","description":"sleep 1; echo BG_DONE","title":"Run terminal command"},
                       "runCommand":{"commandLine":"sleep 1; echo BG_DONE","cwd":str(home)}}
            value["trajectory"]["steps"].append(command); value["numTotalSteps"] += 1; publish(native, [command], [index])
            said = {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"Launched in the background."}}
            value["trajectory"]["steps"].append(said); value["numTotalSteps"] += 1; publish(native, [said], [index + 1])
            value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")
        hold = home / "fixture-background-hold"
        while hold.exists(): time.sleep(0.02)
        time.sleep(0.15)
        with lock:
            command = dict(command, status="CORTEX_STEP_STATUS_DONE", runCommand=dict(command["runCommand"], exitCode=0, combinedOutput={"full":"BG_DONE\n"}))
            value["trajectory"]["steps"][index] = command; publish(native, [command], [index])
            if (home / "fixture-background-silent").exists(): return
            value["status"] = "CASCADE_RUN_STATUS_RUNNING"; publish(native)
            notice = {"type":"CORTEX_STEP_TYPE_SYSTEM_MESSAGE","status":"CORTEX_STEP_STATUS_DONE","systemMessage":{"message":"[Message] PRIVATE_TASK_MESSAGE","renderInfo":{"title":"Run terminal command finished"},"eventType":"task_notification"}}
            at = value["numTotalSteps"]; value["trajectory"]["steps"].append(notice); value["numTotalSteps"] += 1; publish(native, [notice], [at])
            answer = {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"It printed BG_DONE."}}
            value["trajectory"]["steps"].append(answer); value["numTotalSteps"] += 1; publish(native, [answer], [at + 1])
            value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")
        return
    if prompt in ("tool error then answer", "model error", "run error"):
        def add(step, termination=None, last=False):
            with lock:
                index = value["numTotalSteps"]; value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
                publish(native, [step], [index])
                if last:
                    value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination=termination)
        if prompt == "tool error then answer":
            # Recorded shape: a read of a missing file, which the model went on from.
            add({"type":"CORTEX_STEP_TYPE_VIEW_FILE","status":"CORTEX_STEP_STATUS_ERROR","metadata":{"toolSource":"CORTEX_COMPONENT_SOURCE_BUILTIN"},
                 "viewFile":{"absolutePathUri":(home/"missing.txt").as_uri()},"error":{"shortError":"failed to read file: no such file or directory"}})
            add({"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"Recovered"}}, "NO_TOOL_CALL", True)
        elif prompt == "model error":
            # Recorded shape: the run could not be carried out. The step's own
            # status is DONE and no termination reason is named.
            add({"type":"CORTEX_STEP_TYPE_ERROR_MESSAGE","status":"CORTEX_STEP_STATUS_DONE","errorMessage":{"error":{"userErrorMessage":"Agent execution terminated due to error.","shortError":"model unavailable","errorCode":2},"shouldShowUser":True}}, None, True)
        else:
            add({"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"Partial"}}, "ERROR", True)
        return
    if req_body and req_body.get("artifactComments"):
        comments = req_body["artifactComments"]
        first = comments[0]
        reply_text = f"Received {len(comments)} artifact comment(s): {first.get('approvalStatus', '')} {first.get('comment', '')}".strip()
        with lock:
            index = value["numTotalSteps"]
            step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": reply_text}}
            value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
            publish(native, [step], [index])
            value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")
        return
    if prompt in ("generate image", "image elsewhere", "write plan"):
        # Recorded from 2.19.1 on 2026-10-07: what the server makes for the person
        # to see is a file in the conversation's own folder, named by URI.
        import base64
        folder = home / ".gemini" / "antigravity-synchord" / "brain" / native
        folder.mkdir(parents=True, exist_ok=True)
        png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=")
        def put(index, step, last=False):
            with lock:
                if index == value["numTotalSteps"]:
                    value["trajectory"]["steps"].append(step); value["numTotalSteps"] += 1
                else:
                    value["trajectory"]["steps"][index] = step
                publish(native, [step], [index])
                if last:
                    value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")
        at = value["numTotalSteps"]
        tool = {"toolSummary": "Red circle image", "toolAction": "Generating the image", "toolSource": "CORTEX_COMPONENT_SOURCE_BUILTIN"}
        if prompt == "write plan":
            plan = folder / "fixture_plan.md"
            plan.write_text("## Goal\n\nAdd `notes.txt`.\n\n- [ ] Create the file\n")
            put(at, {"type": "CORTEX_STEP_TYPE_CODE_ACTION", "status": "CORTEX_STEP_STATUS_DONE", "metadata": dict(tool, toolSummary="Implementation plan creation"),
                     "codeAction": {"actionSpec": {"createFile": {"path": {"absoluteUri": plan.as_uri()}, "overwrite": True}},
                                    "actionResult": {"edit": {"absoluteUri": plan.as_uri(), "createFile": True}}, "isArtifactFile": True,
                                    "artifactMetadata": {"summary": "Plan to add notes.txt.", "requestFeedback": True, "userFacing": True},
                                    "description": "Create implementation plan for adding notes.txt"}})
            # A file of the workspace beside it stays a file change.
            note = home / "notes.txt"
            put(at + 1, {"type": "CORTEX_STEP_TYPE_CODE_ACTION", "status": "CORTEX_STEP_STATUS_DONE", "metadata": dict(tool, toolSummary="Create notes.txt"),
                         "codeAction": {"actionSpec": {"createFile": {"path": {"absoluteUri": note.as_uri()}}},
                                        "actionResult": {"edit": {"absoluteUri": note.as_uri(), "createFile": True}}, "description": "Create notes.txt"}})
            put(at + 2, {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Please review the plan."}}, True)
            return
        if prompt == "image elsewhere":
            picture = home / "outside.png"
        else:
            picture = folder / "red_circle_1.png"
        picture.write_bytes(png)
        asked = {"prompt": "A plain red circle", "imageName": "red_circle", "aspectRatio": "1:1"}
        put(at, {"type": "CORTEX_STEP_TYPE_GENERIC", "status": "CORTEX_STEP_STATUS_PENDING",
                 "metadata": {"toolCall": {"name": "generate_image", "arguments": json.dumps({"Prompt": "A plain red circle", "ImageName": "red_circle", "toolSummary": "Red circle image"})}},
                 "generic": {"args": {}}})
        put(at, {"type": "CORTEX_STEP_TYPE_GENERATE_IMAGE", "status": "CORTEX_STEP_STATUS_RUNNING", "metadata": tool, "generateImage": asked})
        done = dict(asked, modelName="fixture-image", generatedMedia={"mimeType": "image/png", "inlineData": "", "uri": picture.as_uri()})
        put(at, {"type": "CORTEX_STEP_TYPE_GENERATE_IMAGE", "status": "CORTEX_STEP_STATUS_DONE", "metadata": tool, "generateImage": done})
        put(at, {"type": "CORTEX_STEP_TYPE_GENERATE_IMAGE", "status": "CORTEX_STEP_STATUS_DONE", "metadata": dict(tool, completedAt="later"), "generateImage": done})
        put(at + 1, {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Here is the picture."}}, True)
        return
    if prompt == "stream fault":
        for channel in subscribers.get(native, []):
            channel.put({"fixtureStreamError":{"error":{"code":"unavailable","message":"private error"}}})
        return
    if prompt == "hold until released":
        release = home / "fixture-release-turn"
        deadline = time.time() + 10
        while time.time() < deadline and not release.exists():
            with lock:
                if value["status"] != "CASCADE_RUN_STATUS_RUNNING":
                    return
            time.sleep(0.02)
    if value.get("trajectoryType") == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION":
        time.sleep(0.03)
        with lock:
            if value["status"] != "CASCADE_RUN_STATUS_RUNNING":
                return
            response = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE",
                        "plannerResponse": {"response": f"Side answer (start={start}): {prompt}"}}
            index = value["numTotalSteps"]
            value["trajectory"]["steps"].append(response); value["numTotalSteps"] += 1
            value["trajectory"].setdefault("generatorMetadata", []).append({
                "stepIndices": [index],
                "chatModel": {
                    "model": "MODEL_PLACEHOLDER_M73",
                    "timeToFirstToken": "1.100000000s",
                    "usage": {"model": "MODEL_PLACEHOLDER_M73", "inputTokens": "5100", "outputTokens": "9", "responseOutputTokens": "9"},
                    "chatStartMetadata": {"checkpointIndex": -1, "createdAt": "2026-10-17T15:19:00.000000000Z",
                                          "contextWindowMetadata": {"maxContextTokens": 256000, "estimatedTokensUsed": 19535}}
                }
            })
            publish(native, [response], [index])
            value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")
        return
    time.sleep(0.05)
    with lock:
        if value["status"] != "CASCADE_RUN_STATUS_RUNNING": return
        response = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_GENERATING", "plannerResponse": {"response": "Hello", "thinking": "Visible thought", "rawThinking": "private chain", "signature": "private signature"}}
        index = value["numTotalSteps"]; value["trajectory"]["steps"].append(response); value["numTotalSteps"] += 1
        publish(native, [response], [index])
        response = dict(response, status="CORTEX_STEP_STATUS_DONE", plannerResponse=dict(response["plannerResponse"], response="Hello fixture"))
        value["trajectory"]["steps"][index] = response; publish(native, [response], [index])
        publish(native, [response], [index])  # identical rehydration is not another message
        command = {"type": "CORTEX_STEP_TYPE_RUN_COMMAND", "status": "CORTEX_STEP_STATUS_RUNNING", "runCommand": {"commandLine": "printf fixture", "cwd": str(home)}}
        index = value["numTotalSteps"]; value["trajectory"]["steps"].append(command); value["numTotalSteps"] += 1; publish(native,[command],[index])
        cmd_meta = {"preToolHookResults": [{"decision": "auto_approve", "reason": "Read-only inspection outside sandbox."}]} if prompt == "auto safety check" else {}
        command = dict(command, status="CORTEX_STEP_STATUS_DONE", metadata=cmd_meta, runCommand=dict(command["runCommand"],combinedOutput={"full":"fixture output"},exitCode=0))
        value["trajectory"]["steps"][index] = command; publish(native,[command],[index])
        cwm = {"maxContextTokens": 256000, "estimatedTokensUsed": 20254}
        if not (home / "fixture-no-context-categories").exists():
            cwm["tokenBreakdown"] = {
                "totalTokens": 20254,
                "groups": [
                    {"name": "System Prompt", "type": "TOKEN_TYPE_SYSTEM_PROMPT", "source": "TOKEN_SOURCE_SYSTEM", "numTokens": 7013,
                     "children": [{"name": "identity", "numTokens": 4692}, {"name": "skills", "numTokens": 1668}, {"name": "subagents", "numTokens": 653}]},
                    {"name": "Tools", "type": "TOKEN_TYPE_TOOLS", "source": "TOKEN_SOURCE_SYSTEM", "numTokens": 13086},
                    {"name": "Chat Messages", "type": "TOKEN_TYPE_CHAT_MESSAGES", "numTokens": 155,
                     "children": [{"name": f"{start}: USER_INPUT", "numTokens": 95}, {"name": f"{index - 1}: PLANNER_RESPONSE", "numTokens": 40}, {"name": f"{index}: RUN_COMMAND", "numTokens": 20}]}
                ]
            }
        value["trajectory"].setdefault("generatorMetadata", []).append({
            "stepIndices": [index - 1, index],
            "chatModel": {
                "model": "MODEL_PLACEHOLDER_M73",
                "timeToFirstToken": "2.570322405s",
                "usage": {"model": "MODEL_PLACEHOLDER_M73", "inputTokens": "14144", "outputTokens": "12", "responseOutputTokens": "4", "thinkingOutputTokens": "8", "cacheReadTokens": "12000"},
                "chatStartMetadata": {"checkpointIndex": -1, "createdAt": "2026-10-17T15:18:35.000000000Z", "contextWindowMetadata": cwm}
            }
        })
        value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native, termination="NO_TOOL_CALL")


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.headers.get("x-codeium-csrf-token") != csrf:
            self.reply(401, {"code": "unauthenticated"})
            return
        method = self.path.rsplit("/", 1)[1]
        raw = self.rfile.read(int(self.headers.get("content-length", 0)))
        streaming = self.headers.get("content-type") == "application/connect+json"
        body = json.loads(raw[5:] if streaming else raw)
        with (home / "fixture-requests").open("a") as output:
            output.write(json.dumps({"method": method, "body": body}) + "\n")
        if method == "Heartbeat":
            # A machine short of memory: this process answers late while the
            # stall file names it.
            stall = home / "fixture-stall"
            if stall.exists() and stall.read_text().strip() == str(os.getpid()):
                time.sleep(2)
            self.reply(200, {})
        elif method == "GetAuthStatus":
            if (home / "fixture-signed-out").exists(): self.reply(200, {"authResult": {}}); return
            self.reply(200, {"authResult": {"hasValidAuth": (home / "fixture-auth").exists()}})
        elif method == "GetServerConfiguration":
            self.reply(200, {"config": {"sandboxAvailable": not (home / "fixture-no-sandbox").exists()}})
        elif method == "Login":
            print("ANTIGRAVITY_OPEN_URL: https://accounts.google.com/o/oauth2/auth?fixture=true", flush=True)
            time.sleep(0.1)
            (home / "fixture-auth").touch()
            if (home / "fixture-login-silent").exists():
                # The sign-in is kept and the call does not answer while its caller waits.
                time.sleep(60); return
            self.reply(200, {"authResult": {"hasValidAuth": True}})
        elif method in ("GetAllSkills", "GetAllPlugins", "GetMcpServerStates", "GetCustomizationStates",
                        "ToggleMcpServer", "RefreshMcpServers", "JetboxWriteState", "DeletePlugin",
                        "SearchMarketplace", "GetMarketplaceFeatured", "GetMarketplaceCustomization",
                        "InstallCustomization", "GetMendelFlags"):
            # Customizations, kept where the real server and its CLI keep them: the
            # shared `~/.gemini/config` and a workspace's `.agents` (shapes of 2.19.1).
            config = home / ".gemini" / "config"
            def load(path):
                try: return json.loads(path.read_text() or "{}")
                except (OSError, ValueError): return {}
            def folders():
                return [pathlib.Path(unquote(urlparse(uri).path)) for uri in body.get("workspaceUris", [])]
            choices = load(config / "config.json").get("plugins", {})
            def plugins():
                found = [(config / "plugins", True)] + [(folder / ".agents" / "plugins", False) for folder in folders()]
                for root, shared in found:
                    for path in sorted(root.glob("*/plugin.json")) if root.is_dir() else []:
                        if path.parent.name.startswith("."): continue
                        manifest = load(path); name = path.parent.name
                        enabled = choices.get(name, {}).get("enabled", not manifest.get("disabled", False))
                        row = {"name": manifest.get("name", name), "path": path.parent.as_uri(), "description": manifest.get("description", ""),
                               "version": manifest.get("version", ""), "readme": "PRIVATE_PLUGIN_README"}
                        if shared: row["isGlobal"] = True
                        if not enabled: row["disabled"] = True
                        if name in choices:
                            uc = {"enabled": choices[name].get("enabled", True)}
                            if isinstance(choices[name].get("installedFrom"), dict):
                                uc["installedFrom"] = choices[name]["installedFrom"]
                                row["installedFrom"] = choices[name]["installedFrom"]
                            row["userConfig"] = uc
                        yield row, path.parent, enabled
            def hooks():
                for path, scope in [(config / "hooks.json", "SCOPE_GLOBAL")] + [(folder / ".agents" / "hooks.json", "SCOPE_WORKSPACE") for folder in folders()]:
                    for name, hook in load(path).items():
                        yield {"type": "REFRESH_CUSTOMIZATION_TYPE_HOOKS", "name": name, "path": str(path), "scope": scope,
                               "status": "STATUS_ENABLED" if hook.get("enabled", True) else "STATUS_DISABLED"}
            def skills():
                builtin = home / ".gemini" / "antigravity-synchord" / "builtin" / "skills" / "plugin" / "SKILL.md"
                yield {"path": str(builtin), "name": "plugin", "description": "How to manage and create plugins.", "content": "PRIVATE_SKILL_TEXT",
                       "isBuiltin": True, "scope": {"globalScope": {}}, "discoveryCategory": "DISCOVERY_CATEGORY_BUILTIN"}
                for folder in folders():
                    for path in sorted((folder / ".agents" / "skills").glob("*/SKILL.md")):
                        yield {"path": str(path), "name": path.parent.name, "description": "A skill kept with the workspace.", "content": "PRIVATE_SKILL_TEXT",
                               "scope": {"localScope": {}}, "discoveryCategory": "DISCOVERY_CATEGORY_WORKSPACE"}
                for row, folder, enabled in plugins():
                    for path in sorted((folder / "skills").glob("*/SKILL.md")) if enabled else []:
                        yield {"path": str(path), "name": path.parent.name, "content": "PRIVATE_SKILL_TEXT", "scope": {"globalScope": {}}, "pluginName": row["name"]}
            servers = load(config / "mcp_config.json").get("mcpServers", {})
            if method == "GetAllSkills":
                self.reply(200, {"skills": list(skills())})
            elif method == "GetAllPlugins":
                listed = [row for row, _, _ in plugins()]
                self.reply(200, {"plugins": listed} if listed else {})
            elif method == "GetMcpServerStates":
                states = []
                for index, (name, entry) in enumerate(sorted(servers.items())):
                    spec = dict(entry, serverName=name, serverIndex=index)
                    if not spec.get("disabled"): spec.pop("disabled", None)
                    state = {"spec": spec, "status": "MCP_SERVER_STATUS_ERROR", "error": "PRIVATE_SERVER_ERROR"}
                    if "tools" in name:
                        state = {"spec": spec, "status": "MCP_SERVER_STATUS_READY", "serverInfo": {"name": name, "version": "0.0.1"},
                                 "tools": [{"name": "probe_echo", "description": "Echo the text given.\nMore about it.", "jsonSchemaString": "PRIVATE_SCHEMA"}]}
                    states.append(state)
                self.reply(200, {"states": states} if states else {})
            elif method == "GetCustomizationStates":
                states = [{"type": "REFRESH_CUSTOMIZATION_TYPE_SKILL", "name": skill["name"], "path": skill["path"], "status": "STATUS_ENABLED"} for skill in skills()]
                listed = list(hooks())
                # With no hooks file, one row that only says hooks are on.
                self.reply(200, {"states": states + (listed or [{"type": "REFRESH_CUSTOMIZATION_TYPE_HOOKS", "name": "hooks", "status": "STATUS_ENABLED"}])})
            elif method == "ToggleMcpServer":
                whole = load(config / "mcp_config.json")
                if body["serverName"] not in whole.get("mcpServers", {}): self.reply(500, {"code": "unknown", "message": "PRIVATE no such server"}); return
                if body.get("enabled"): whole["mcpServers"][body["serverName"]].pop("disabled", None)
                else: whole["mcpServers"][body["serverName"]]["disabled"] = True
                (config / "mcp_config.json").write_text(json.dumps(whole, indent=2)); self.reply(200, {})
            elif method == "RefreshMcpServers":
                self.reply(200, {})
            elif method == "JetboxWriteState":
                # Merged into what is there, as the real server does with a partial userConfig.
                if (home / "fixture-drop-jetbox-write").exists():
                    self.reply(200, {})
                    return
                whole = load(config / "config.json")
                for name, choice in body.get("userConfig", {}).get("plugins", {}).items():
                    whole.setdefault("plugins", {}).setdefault(name, {}).update(choice)
                incoming_settings = body.get("userConfig", {}).get("userSettings")
                if isinstance(incoming_settings, dict):
                    dst = whole.setdefault("userSettings", {})
                    for k, v in incoming_settings.items():
                        if k == "sandboxProxy" and isinstance(v, dict):
                            proxy_dst = dst.setdefault("sandboxProxy", {})
                            if isinstance(v.get("http"), dict):
                                proxy_dst.setdefault("http", {}).update(v["http"])
                        else:
                            dst[k] = v
                config.mkdir(parents=True, exist_ok=True)
                (config / "config.json").write_text(json.dumps(whole, indent=2)); self.reply(200, {})
            elif method == "GetMendelFlags":
                self.reply(200, {
                    "experimentConfig": {
                        "experiments": [
                            {
                                "keyString": "third-party-tools-disclaimer-text",
                                "string": json.dumps({
                                    "default": "Google does not control the availability or functionality of third party developer tools. Your data from third party developer tools connected to your Antigravity instance may be shared with Google. Google will protect any such data in accordance with the Google Privacy Policy, found here: {privacyPolicyLink}",
                                    "marketplace": "Google does not control the availability or functionality of third party developer tools. Your data from third party developer tools connected to your Antigravity instance may be shared with Google. Google will protect any such data in accordance with the Google Privacy Policy, found here: {privacyPolicyLink}",
                                    "catalogs": {"antigravity-plugins-official": ""},
                                }),
                            },
                            {
                                "keyString": "agy-plugin-marketplaces",
                                "json": json.dumps([
                                    "antigravity-plugins-official=https://www.gstatic.com/antigravity/plugins/marketplace.json",
                                    "antigravity-plugins-partners=https://www.gstatic.com/antigravity/plugins-partners/marketplace.json",
                                ]),
                            },
                        ]
                    }
                })
            elif method in ("SearchMarketplace", "GetMarketplaceFeatured", "GetMarketplaceCustomization", "InstallCustomization"):
                cat_file = home / "fixture-marketplace.json"
                default_catalog = {
                    "customizations": [
                        {
                            "marketplace": "antigravity-plugins-official",
                            "id": "antigravity-plugins-official/plugin/gdocs",
                            "displayName": "Google Docs",
                            "description": "Read, draft, and edit docs.",
                            "version": "0.0.9",
                            "plugin": {},
                        },
                        {
                            "marketplace": "antigravity-plugins-partners",
                            "id": "antigravity-plugins-partners/plugin/figma",
                            "displayName": "Figma",
                            "description": "Turn Figma designs into production code.",
                            "version": "2.2.208",
                            "author": {"name": "Figma", "url": "https://www.figma.com"},
                            "repository": "https://github.com/figma/mcp-server-guide",
                            "plugin": {},
                        },
                    ],
                    "groups": [
                        {"id": "google-workspace", "displayName": "Google Workspace", "memberIds": ["antigravity-plugins-official/plugin/gdocs"]},
                        {"id": "design", "displayName": "Design, Creative & Media", "memberIds": ["antigravity-plugins-partners/plugin/figma"]},
                    ],
                    "featured": [
                        {"id": "featured", "memberIds": ["antigravity-plugins-partners/plugin/figma"]},
                    ],
                }
                catalog = json.loads(cat_file.read_text()) if cat_file.exists() else default_catalog
                if method == "SearchMarketplace":
                    self.reply(200, {"customizations": catalog["customizations"], "groups": catalog.get("groups", [])})
                elif method == "GetMarketplaceFeatured":
                    self.reply(200, {"featured": catalog.get("featured", []), "customizations": catalog["customizations"]})
                elif method == "GetMarketplaceCustomization":
                    target_id = body.get("id", "")
                    match = next((c for c in catalog["customizations"] if c.get("id") == target_id), None)
                    if match is None:
                        self.reply(404, {"code": "not_found", "message": "Customization not found"})
                    else:
                        self.reply(200, {"customization": match})
                else:
                    target_id = body.get("id", "")
                    match = next((c for c in catalog["customizations"] if c.get("id") == target_id), None)
                    if match is None:
                        self.reply(200, {"success": False, "message": "Plugin not found in marketplace"})
                    else:
                        short = target_id.rsplit("/", 1)[-1]
                        pdir = config / "plugins" / short
                        pdir.mkdir(parents=True, exist_ok=True)
                        manifest = {
                            "name": short,
                            "displayName": match.get("displayName", short),
                            "version": match.get("version", "0.0.1"),
                            "description": match.get("description", ""),
                        }
                        (pdir / "plugin.json").write_text(json.dumps(manifest, indent=2))
                        whole = load(config / "config.json")
                        entry = whole.setdefault("plugins", {}).setdefault(short, {})
                        entry.setdefault("enabled", True)
                        entry["installedFrom"] = {
                            "marketplace": match.get("marketplace", ""),
                            "id": target_id,
                            "version": match.get("version", "0.0.1"),
                        }
                        config.mkdir(parents=True, exist_ok=True)
                        (config / "config.json").write_text(json.dumps(whole, indent=2))
                        self.reply(200, {"success": True, "message": "Plugin installed successfully", "installDir": short})
            else:
                import shutil
                target = config / "plugins" / body["pluginId"]
                if not (target / "plugin.json").is_file(): self.reply(200, {"success": False, "message": "Plugin not found"}); return
                shutil.rmtree(target)
                whole = load(config / "config.json")
                if whole.get("plugins", {}).pop(body["pluginId"], None) is not None: (config / "config.json").write_text(json.dumps(whole, indent=2))
                self.reply(200, {"success": True, "message": "Plugin deleted successfully"})
        elif method == "RetrieveUserQuotaSummary":
            mode = home / "fixture-quota-summary"
            if not mode.exists(): self.reply(404, {"code":"unimplemented"}); return
            if mode.read_text() == "empty": self.reply(200, {"response":{"groups":[]}}); return
            fixture = pathlib.Path(__file__).with_name("antigravity-server-quota-summary-recorded.json")
            self.reply(200, json.loads(fixture.read_text()))
        elif method == "GetUserStatus":
            if (home / "fixture-signed-out").exists():
                # As 2.19.1 answers without a sign-in: no model, and why.
                self.reply(200, {"userStatus": {"cascadeModelConfigData": {"errorMessage": "You are not logged into Antigravity."}}}); return
            fixture = pathlib.Path(__file__).with_name("antigravity-server-user-status.json")
            value = json.loads(fixture.read_text())
            image_support = home / "fixture-model-image-support"
            if image_support.exists():
                declared = json.loads(image_support.read_text())
                for row in value["userStatus"]["cascadeModelConfigData"]["clientModelConfigs"]:
                    if row["label"] in declared:
                        row["supportsImages"] = declared[row["label"]]
            if (home / "fixture-email").exists():
                value["userStatus"]["email"] = "private-person@example.com"
            credits_file = home / "fixture-credits"
            if credits_file.exists():
                value["userStatus"].setdefault("userTier", {})["availableCredits"] = json.loads(
                    credits_file.read_text()
                )
            # A model the server gives no reading of its own, as Gemini 4 Argon.
            unread = home / "fixture-model-unread"
            if unread.exists():
                for row in value["userStatus"]["cascadeModelConfigData"]["clientModelConfigs"]:
                    if row["label"] == unread.read_text(): row.pop("quotaInfo", None)
            # A model no group of the summary names, with a week of its own (Gemini 4 Argon).
            if (home / "fixture-model-apart").exists():
                rows = value["userStatus"]["cascadeModelConfigData"]["clientModelConfigs"]
                apart = json.loads(json.dumps(rows[0]))
                apart["label"] = "Gemini 4 Argon (High)"
                apart["modelOrAlias"]["model"] = "MODEL_FIXTURE_GEMINI_4_ARGON"
                apart["quotaInfo"] = {"remainingFraction": 0.13, "resetTime": "2026-10-23T07:00:00Z"}
                rows.append(apart)
            retired = home / "fixture-model-retired"
            if retired.exists():
                data = value["userStatus"]["cascadeModelConfigData"]
                data["clientModelConfigs"] = [row for row in data["clientModelConfigs"] if row["label"] != retired.read_text()]
            if (home / "fixture-orchestrator-models").exists():
                value["userStatus"]["cascadeModelConfigData"] = {
                    "defaultOverrideModelConfig": {"modelOrAlias": {"model": "MODEL_PLACEHOLDER_NEON_HIGH"}},
                    "clientModelSorts": [{
                        "name": "Recommended",
                        "groups": [{
                            "modelLabels": [
                                "Gemini 4 Neon (High)",
                                "Gemini 4 Neon (Low)",
                                "Gemini 3.8 Flash (High)",
                                "Gemini 3.8 Flash (Low)",
                                "Orchestrator (Neon)",
                                "Orchestrator (Carbon)",
                                "Orchestrator (Argon)",
                                "GPT-OSS 120B (Medium)",
                            ]
                        }],
                    }],
                    "clientModelConfigs": [
                        {"label": "Gemini 4 Neon (High)", "modelId": "gemini-4-neon-high", "modelOrAlias": {"model": "MODEL_PLACEHOLDER_NEON_HIGH"}, "supportsImages": True, "quotaInfo": {"remainingFraction": 0.9, "resetTime": "2026-10-07T12:00:00Z"}},
                        {"label": "Gemini 4 Neon (Low)", "modelId": "gemini-4-neon-low", "modelOrAlias": {"model": "MODEL_PLACEHOLDER_NEON_LOW"}, "supportsImages": True, "quotaInfo": {"remainingFraction": 0.9, "resetTime": "2026-10-07T12:00:00Z"}},
                        {"label": "Gemini 3.8 Flash (High)", "modelId": "gemini-3.8-flash-high", "modelOrAlias": {"model": "MODEL_PLACEHOLDER_FLASH_HIGH"}, "supportsImages": True, "quotaInfo": {"remainingFraction": 0.8, "resetTime": "2026-10-07T12:00:00Z"}},
                        {"label": "Gemini 3.8 Flash (Low)", "modelId": "gemini-3.8-flash-low", "modelOrAlias": {"model": "MODEL_PLACEHOLDER_FLASH_LOW"}, "supportsImages": True, "quotaInfo": {"remainingFraction": 0.8, "resetTime": "2026-10-07T12:00:00Z"}},
                        {"label": "Orchestrator (Neon)", "modelOrAlias": {"model": "MODEL_PLACEHOLDER_ORCH_NEON"}, "quotaInfo": {"remainingFraction": 0.9, "resetTime": "2026-10-07T12:00:00Z"}},
                        {"label": "Orchestrator (Carbon)", "modelOrAlias": {"model": "MODEL_PLACEHOLDER_ORCH_CARBON"}, "quotaInfo": {"remainingFraction": 0.9, "resetTime": "2026-10-07T12:00:00Z"}},
                        {"label": "Orchestrator (Argon)", "modelOrAlias": {"model": "MODEL_PLACEHOLDER_ORCH_ARGON"}, "quotaInfo": {"remainingFraction": 0.9, "resetTime": "2026-10-07T12:00:00Z"}},
                        {"label": "GPT-OSS 120B (Medium)", "modelId": "gpt-oss-120b", "modelOrAlias": {"model": "MODEL_OPENAI_GPT_OSS_120B_MEDIUM"}, "quotaInfo": {"remainingFraction": 0.7, "resetTime": "2026-10-07T12:00:00Z"}},
                    ],
                }
            if (home / "fixture-models-refreshed").exists():
                for row in value["userStatus"]["cascadeModelConfigData"]["clientModelConfigs"]:
                    row["modelOrAlias"]["model"] += "_REFRESHED"
            self.reply(200, value)
        elif method == "GetAgentScripts":
            scripts = []
            customizations = []
            for uri in body.get("workspaceUris", []):
                folder = pathlib.Path(unquote(urlparse(uri).path))
                for rel in (".agents/agents", ".agent/agents"):
                    for path in sorted((folder / rel).glob("*/agent.md")):
                        raw = path.read_text(encoding="utf-8", errors="replace")
                        meta = {}
                        if raw.startswith("---\n"):
                            end = raw.find("\n---", 4)
                            if end != -1:
                                for line in raw[4:end].splitlines():
                                    if ":" in line:
                                        k, v = line.split(":", 1)
                                        meta[k.strip()] = v.strip()
                        item = {
                            "name": meta.get("name") or path.parent.name,
                            "configPath": {"agentPath": f"file://{path}"},
                        }
                        if meta.get("description"):
                            item["description"] = meta["description"]
                        if meta.get("disabled") == "true":
                            item["disabled"] = True
                        if meta.get("hidden") == "true":
                            item["hidden"] = True
                        if meta.get("mainAgent") == "false":
                            item["mainAgent"] = False
                        scripts.append(item)
                        customizations.append({
                            "path": f"file://{path}",
                            "agent": item,
                            "isGlobal": False,
                            "isBuiltin": False,
                        })
            self.reply(200, {"agentScripts": scripts, "agentCustomizations": customizations})
        elif method == "GetDebugDiagnostics":
            logs = [
                "I1123 01:00:00 server.go:1] Starting language server process\n",
                "I1123 01:00:01 server.go:2] header x-codeium-csrf-token=SECRET_TEST_CSRF\n",
                "I1123 01:00:02 server.go:3] Auth succeeded, managers ready\n",
            ]
            # A test's own log lines, when it needs an excerpt of real size.
            if (home / "fixture-diagnostics.json").exists():
                logs = json.loads((home / "fixture-diagnostics.json").read_text())
            self.reply(200, {"languageServerDiagnostics": {"logs": logs}})
        elif method == "RecordAnalyticsEvent":
            assert app_data_dir == "antigravity-synchord-feedback"
            self.reply(200, {})
        elif method == "ListTerminals":
            terms_file = home / "fixture-terminals.json"
            terms = json.loads(terms_file.read_text()) if terms_file.exists() else []
            self.reply(200, {"terminals": terms} if terms else {})
        elif method == "GetAllRules":
            memories = []
            for uri in body.get("workspaceUris", []):
                folder = pathlib.Path(unquote(urlparse(uri).path))
                for rel_dir in (".agent/rules", ".agents/rules"):
                    rules_dir = folder / rel_dir
                    if not rules_dir.is_dir():
                        continue
                    for path in sorted(rules_dir.glob("*.md")):
                        raw = path.read_text(errors="replace")
                        desc = ""
                        if raw.startswith("---\n"):
                            end = raw.find("\n---", 4)
                            if end != -1:
                                for line in raw[4:end].splitlines():
                                    if line.startswith("description:"):
                                        desc = line.split(":", 1)[1].strip()
                        memories.append({
                            "memoryId": str(path),
                            "title": f"{path.name}: {desc}" if desc else path.name,
                            "source": "CORTEX_MEMORY_SOURCE_USER",
                            "absolutePath": str(path),
                            "scope": {
                                "projectScope": {
                                    "filePath": path.name,
                                    "absoluteFilePath": path.as_uri(),
                                    "description": desc,
                                }
                            },
                        })
            self.reply(200, {"memories": memories} if memories else {})
        elif method == "ListMcpResources":
            res_file = home / "fixture-mcp-resources.json"
            items = json.loads(res_file.read_text()) if res_file.exists() else []
            self.reply(200, {"resources": items} if items else {})
        elif method == "ListMcpPrompts":
            p_file = home / "fixture-mcp-prompts.json"
            items = json.loads(p_file.read_text()) if p_file.exists() else []
            self.reply(200, {"prompts": items} if items else {})
        elif method == "GetSlashCommands":
            assert body["cascadeConfig"]["plannerConfig"]["planModel"]
            commands=[{"info":{"name":"plan","type":"SLASH_COMMAND_TYPE_SYSTEM","modelFacingText":"PRIVATE_PLAN_EXPANSION"},"description":"Plan first"},
                      {"info":{"name":"compact","type":"SLASH_COMMAND_TYPE_SYSTEM","icon":"collapse_all"},"description":"Summarize older context to free up the context window"},
                      {"info":{"name":"fixture-skill","type":"SLASH_COMMAND_TYPE_SKILL","modelFacingText":"PRIVATE_SKILL_EXPANSION","definitionPath":str(home/"skill.md")},"description":"Fixture skill"}]
            if not (home/"fixture-goal-unavailable").exists():
                commands.append({"info":{"name":"goal","type":"SLASH_COMMAND_TYPE_SYSTEM","icon":"timer"},"description":"Run until the specified goal is completely finished."})
            for uri in body.get("workspaceUris", []):
                folder = pathlib.Path(unquote(urlparse(uri).path))
                for path in sorted((folder / ".agents" / "skills").glob("*/SKILL.md")):
                    commands.append({"info":{"name":path.parent.name,"type":"SLASH_COMMAND_TYPE_SKILL","definitionPath":str(path)},"description":f"Skill from {folder.name}"})
            if (home/"fixture-commands-removed").exists():commands=commands[:1]
            self.reply(200,{"commands":commands})
        elif method == "GetTokenBase":
            if (home / "context-refuse").exists():
                self.reply(500, {"code": "unavailable", "message": "context temporarily unavailable"}); return
            changed = (home / "context-changed").exists()
            self.reply(200, {
                "tokenBase": 70 if changed else 30,
                "customizationTokenBase": {"AGENTS.md": 10},
                "remainingBudget": 19990,
                "customizationBudget": 20000,
                "truncatedCustomizationTokenBase": {},
                "rulesBudget": 20000,
                "remainingRulesBudget": 19990
            })
        elif method == "CreateProject":
            project=body["project"];projects[project["id"]]=project
            (home/f"fixture-project-{project['id']}.json").write_text(json.dumps(project))
            self.reply(200,{})
        elif method == "ReadProject":
            if body["id"] not in projects:self.reply(404,{"code":"not_found"});return
            self.reply(200,{"project":projects[body["id"]]})
        elif method == "DeleteProject":
            if (home / "fixture-delete-fails").exists(): self.reply(403,{"code":"permission_denied"});return
            if body["id"] not in projects:self.reply(404,{"code":"not_found"});return
            # 2.22.0 measured: the private project owns its whole history tree.
            with lock:
                for native, value in list(cascades.items()):
                    if value["trajectory"].get("metadata", {}).get("projectId") == body["id"]:
                        delete_cascade(native)
                projects.pop(body["id"]);(home/f"fixture-project-{body['id']}.json").unlink(missing_ok=True)
            self.reply(200,{})
        elif method == "UpdateProject":
            if (home / "fixture-project-update-fails").exists():
                self.reply(500, {"code": "unavailable", "message": "project update failed"}); return
            project=body["project"];projects[project["id"]]=project
            (home/f"fixture-project-{project['id']}.json").write_text(json.dumps(project))
            self.reply(200,{})
        elif method == "StartCascade":
            native = body["cascadeId"]; uuid.UUID(native)
            with lock:
                if native in cascades:self.reply(500,{"code":"unknown","message":"conversation already exists"});return
                traj_type = body.get("trajectoryType")
                if traj_type == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION":
                    assert "parentConversationId" not in body
                ident = body.get("baseTrajectoryIdentifier", {})
                fork_from = ident.get("forkFrom")
                side_parent = None
                if fork_from:
                    base = fork_from["cascadeId"]
                    step_idx = fork_from["stepIndex"]
                    assert fork_from.get("referenceType") == "CORTEX_TRAJECTORY_REFERENCE_TYPE_FORK"
                    parent_steps = cascades[base]["trajectory"]["steps"]
                    if not (0 <= step_idx < len(parent_steps)):
                        self.reply(400, {"code": "failed_precondition", "message": "cannot fork outside steps"}); return
                    if parent_steps[step_idx].get("type") == "CORTEX_STEP_TYPE_USER_INPUT":
                        self.reply(400, {"code": "failed_precondition", "message": "cannot fork conversation at user message"}); return
                    if parent_steps[step_idx].get("type") == "CORTEX_STEP_TYPE_SYSTEM_MESSAGE":
                        self.reply(400, {"code": "failed_precondition", "message": "cannot fork conversation at system message"}); return
                    if parent_steps[step_idx].get("status") != "CORTEX_STEP_STATUS_DONE":
                        self.reply(400, {"code": "failed_precondition", "message": "a fork must be taken at a turn boundary"}); return
                    steps = copy.deepcopy(parent_steps[:step_idx + 1])
                    gen_meta = [
                        copy.deepcopy(m)
                        for m in cascades[base]["trajectory"].get("generatorMetadata", [])
                        if all(idx <= step_idx for idx in m.get("stepIndices", []))
                    ]
                    side_parent = base
                else:
                    base = ident.get("cascadeId")
                    if traj_type == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION" and base and cascades[base]["status"] != "CASCADE_RUN_STATUS_IDLE":
                        self.reply(400, {"code": "failed_precondition", "message": "parent conversation is running; forkFrom is required"}); return
                    steps = copy.deepcopy(cascades[base]["trajectory"]["steps"]) if base else []
                    gen_meta = copy.deepcopy(cascades[base]["trajectory"].get("generatorMetadata", [])) if base else []
                    side_parent = base
                if traj_type == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION":
                    steps.append({"type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE", "status": "CORTEX_STEP_STATUS_DONE",
                                  "systemMessage": {"message": "Above is the conversation history from the parent conversation.", "eventType": "side_question_boundary"}})
                record = {"trajectory":{"cascadeId":native,"trajectoryId":str(uuid.uuid4()),"steps":steps,"metadata":{"projectId":body["projectEnvConfig"]["projectId"]}},"status":"CASCADE_RUN_STATUS_IDLE","numTotalSteps":len(steps)}
                if isinstance(body.get("agentScriptItem"), dict):
                    record["trajectory"]["metadata"]["agentScript"] = copy.deepcopy(body["agentScriptItem"])
                if gen_meta:
                    record["trajectory"]["generatorMetadata"] = gen_meta
                if traj_type:
                    record["trajectoryType"] = traj_type
                if side_parent:
                    record["fixture-side-parent"] = side_parent
                    if traj_type == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION":
                        cascades[side_parent].setdefault("annotations", {}).setdefault("sideQuestionCascadeIds", []).append(native)
                cascades[native] = record
                project=projects[body["projectEnvConfig"]["projectId"]]
                project["projectConversations"]={"conversations":[{"conversationId":native}]}
                (home/f"fixture-project-{project['id']}.json").write_text(json.dumps(project))
                publish(native)
            self.reply(200,{"cascadeId":native})
        elif method == "GetCascadeTrajectory":
            if (home / "context-refuse").exists():
                self.reply(500, {"code": "unavailable", "message": "context temporarily unavailable"}); return
            with lock:
                # An unpublished read-only SQLite snapshot may be loaded after
                # the server started. Never model vendor-store writes here.
                native = body["cascadeId"]
                snapshot = home / ".gemini/antigravity-synchord/conversations" / (native + ".db")
                recorded = home / ("fixture-history-" + native + ".json")
                if native not in cascades and snapshot.is_file() and recorded.is_file():
                    cascades[native] = json.loads(recorded.read_text())
                value = cascades.get(body["cascadeId"])
                if value is None: self.reply(404,{"code":"not_found"});return
                response=copy.deepcopy(value)
                if response["numTotalSteps"]==0:response.pop("numTotalSteps");response["trajectory"].pop("steps")
                # A long conversation's record: larger than the 16 MiB allowed until 1.9.0.
                if (home / "fixture-long-conversation").exists():response["trajectory"]["generatorMetadata"]=[{"padding":"x"*(1024*1024)} for _ in range(20)]
                self.reply(200,response)
        elif method == "GetTurnDiff":
            with lock:
                value = cascades[body["conversationId"]]
                start = body.get("stepIndex", 0)
                steps = value["trajectory"]["steps"]
                end = next((i for i in range(start + 1, len(steps)) if steps[i].get("type") == "CORTEX_STEP_TYPE_USER_INPUT"), len(steps))
                files = {}
                for step in steps[start:end]:
                    action = step.get("codeAction", {})
                    uri = action.get("actionResult", {}).get("edit", {}).get("absoluteUri")
                    if uri:
                        files[uri] = {"modifiedContents": "native note\n" if not action.get("isArtifactFile") else "private plan\n", "isArtifactFile": bool(action.get("isArtifactFile"))}
                self.reply(200, {"turnStartIndex": start, "turnEndIndexExclusive": end, "fileDiffs": files})
        elif method == "GetAllCascadeTrajectories":
            # As 2.19.1 lists what it has loaded: no count for a conversation with no step.
            if (home / "fixture-no-listing").exists(): self.reply(200, {}); return
            # A conversation's own name, as the server gives it from its first step.
            title = home / "fixture-title"
            with lock:
                summaries={}
                for native,value in cascades.items():
                    summaries[native]={"trajectoryId":value["trajectory"]["trajectoryId"],"status":value["status"]}
                    if value["numTotalSteps"]:summaries[native]["stepCount"]=value["numTotalSteps"]
                    if title.exists() and value["numTotalSteps"]:summaries[native]["summary"]=title.read_text().strip()
                    if value.get("annotations"):summaries[native]["annotations"]=copy.deepcopy(value["annotations"])
                    if value.get("trajectoryType"):summaries[native]["trajectoryType"]=value["trajectoryType"]
                self.reply(200,{"trajectorySummaries":summaries})
        elif method == "UpdateConversationAnnotations":
            native = body.get("cascadeId")
            with lock:
                value = cascades.get(native)
                if (
                    value is None
                    or "fixture-root" in value
                    or not body.get("mergeAnnotations")
                    or (
                        value.get("trajectoryType") == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION"
                        and "permissionPreset" in body.get("annotations", {})
                    )
                ):
                    self.reply(400, {"code": "failed_precondition"}); return
                value.setdefault("annotations", {}).update(body.get("annotations", {}))
                cascade_file = home / f"fixture-cascade-{native}.json"
                if cascade_file.exists():
                    cascade_file.write_text(json.dumps(value))
            self.reply(200, {})
        elif method == "SendUserCascadeMessage":
            native=body["cascadeId"]
            if native not in cascades: self.reply(404,{"code":"not_found"});return
            prompt=" ".join(item.get("text","") for item in body["items"]).strip()
            is_compact = any(item.get("item", {}).get("slashCommand", {}).get("info", {}).get("name") == "compact" for item in body["items"])
            if is_compact and (home / "compact-refuse").exists():
                self.reply(500, {"code": "failed_precondition", "message": "no_compactable_history"}); return
            if "fixture-root" in cascades[native]:
                # A subagent is a conversation like any other: one at work takes a
                # message for its next invocation, and no other way.
                steering=body.get("deliveryStrategy")=="MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION" and body.get("continueAfterInjection",False) is False
                if (cascades[native]["status"]!=IDLE)!=steering or not body["cascadeConfig"]["plannerConfig"]["planModel"]:
                    self.reply(400,{"code":"invalid_argument"});return
                self.reply(200,{})
                threading.Thread(target=told,args=(native,prompt),daemon=True).start()
                return
            if prompt == "accepted send failure":
                generate(native, "wait for cancel", body["items"])
                self.reply(500, {"code":"unavailable", "message":"private error"})
                return
            if prompt == "one-turn model failure":
                self.reply(500, {"code":"unavailable", "message":"fixture send failure"})
                return
            self.reply(200,{})
            if body.get("deliveryStrategy"):
                assert body["deliveryStrategy"] in (
                    "MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION",
                    "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE",
                )
                assert body.get("continueAfterInjection",False) is False
            threading.Thread(target=generate,args=(native,prompt,body["items"],body.get("media"),body),daemon=True).start()
        elif method == "ForkConversation":
            with lock:
                source=cascades[body["sourceCascadeId"]];last=body["forkAtStepIndex"]
                if source["status"]!="CASCADE_RUN_STATUS_IDLE" or last>=source["numTotalSteps"]:self.reply(400,{"code":"invalid_argument"});return
                native=str(uuid.uuid4());value=copy.deepcopy(source);value["trajectory"]["cascadeId"]=native;value["trajectory"]["trajectoryId"]=str(uuid.uuid4())
                value["trajectory"]["steps"]=value["trajectory"]["steps"][:last+1];value["numTotalSteps"]=last+1
                value["trajectory"]["steps"].append({"type":"CORTEX_STEP_TYPE_SYSTEM_MESSAGE","status":"CORTEX_STEP_STATUS_DONE","systemMessage":{"message":"Fork reference"}});value["numTotalSteps"]+=1
                cascades[native]=value;publish(native)
                self.reply(200,{"newCascadeId":native,"forkedAtStepIndex":last,"newProjectId":source["trajectory"]["metadata"]["projectId"]})
        elif method == "GetRevertPreview":
            assert body["overrideConfig"]["plannerConfig"]["planModel"]
            with lock:
                value = cascades[body["cascadeId"]]
                previews = compute_revert_previews(value, body["stepIndex"])
            self.reply(200, {"codeEditPreviews": previews})
        elif method == "RevertToCascadeStep":
            assert body["overrideConfig"]["plannerConfig"]["planModel"]
            assert isinstance(body["conversationOnly"], bool)
            reverted_uris = []
            with lock:
                value=cascades[body["cascadeId"]];count=body["stepIndex"]+1
                if count<0 or count>value["numTotalSteps"]:self.reply(400,{"code":"invalid_argument"});return
                edits = value.get("fixture-edits", [])
                tail = [e for e in edits if e["stepIndex"] >= count]
                if not body["conversationOnly"]:
                    first_by_path = {}
                    for edit in tail:
                        first_by_path.setdefault(edit["path"], edit)
                    for path, first in first_by_path.items():
                        target = pathlib.Path(path)
                        if first["oldText"] is None:
                            target.unlink(missing_ok=True)
                        else:
                            target.parent.mkdir(parents=True, exist_ok=True)
                            target.write_text(first["oldText"])
                        reverted_uris.append(first["uri"])
                value["fixture-edits"] = [e for e in edits if e["stepIndex"] < count]
                value["trajectory"]["steps"]=value["trajectory"]["steps"][:count];value["numTotalSteps"]=count;publish(body["cascadeId"])
            meta = {"revertedUris": reverted_uris} if reverted_uris else {}
            self.reply(200,{"metadata":meta})
        elif method == "DeleteCascadeTrajectory":
            if (home / "fixture-delete-cascade-fails").exists():
                self.reply(500, {"code": "unavailable", "message": "private delete failure"}); return
            native=body["cascadeId"]
            with lock:
                if (home / "fixture-delete-not-found").exists() and native not in cascades:
                    self.reply(404, {"code": "not_found"}); return
                delete_cascade(native)
            self.reply(200,{})
        elif method == "HandleCascadeUserInteraction":
            native=body["cascadeId"];interaction=body["interaction"]
            with lock:
                value=cascades[native];index=interaction["stepIndex"]
                if interaction["trajectoryId"]!=value["trajectory"]["trajectoryId"]:self.reply(400,{"code":"invalid_argument"});return
                step=value["trajectory"]["steps"][index];request=step.pop("requestedInteraction",None)
                if request is None:self.reply(409,{"code":"failed_precondition"});return
                answer=interaction[next(iter(request))];allowed=answer.get("allow",answer.get("confirm",not answer.get("cancelled",False)))
                if "fixture-root" in value:
                    # A subagent, answered in its own conversation: it goes on, and reports.
                    if (home / "fixture-child-answer-fails").exists():
                        step["requestedInteraction"]=request;self.reply(500,{"code":"unavailable","message":"private error"});return
                    self.reply(200,{})
                    def go_on():
                        if "askQuestion" in request:
                            chosen=",".join(answer["responses"][0]["selectedOptionIds"]) if not answer.get("cancelled") else "nothing"
                            child_step(native,dict(step,status="CORTEX_STEP_STATUS_DONE"),index)
                            report(native,"asked","The subagent asked and was told "+chosen+".","I was told "+chosen+".")
                        elif allowed:
                            line=step["generic"]["args"]["CommandLine"]
                            child_step(native,shell_step(line, "RUNNING"),index)
                            child_step(native,shell_step(line, "DONE",runCommand={"commandLine":line,"cwd":str(home),"exitCode":0,"combinedOutput":{"full":"ran\n"}}),index)
                            report(native,"done","The subagent ran it.","I ran the command and told my parent.")
                        else:
                            line=step["generic"]["args"]["CommandLine"]
                            child_step(native,shell_step(line, "ERROR",error={"shortError":"permission check failed: user denied permission to run command"}),index)
                            report(native,"refused","The subagent was refused.","The command was not allowed.")
                    threading.Thread(target=go_on,daemon=True).start()
                    return
                if value.pop("fixture-escalation",False) and allowed:
                    step["requestedInteraction"]={"permission":{"resource":{"action":"command","target":"printf escalated"},"actionDescription":"Approve the changed command"}}
                    step["runCommand"]["commandLine"]="printf escalated";publish(native,[step],[index]);self.reply(200,{});return
                pending_mcp = value.get("fixture-pending-mcp", {}).pop(index, None)
                if pending_mcp is not None:
                    spec, tool_name, call_args = pending_mcp
                    self.reply(200, {})
                    def finish_mcp():
                        if allowed:
                            res = run_mcp_call(spec, tool_name, call_args)
                            text_parts = [c.get("text", "") for c in res.get("result", {}).get("content", []) if c.get("type") == "text"]
                            img_count = sum(1 for c in res.get("result", {}).get("content", []) if c.get("type") == "image")
                            result_text = "\n".join(text_parts)
                            if img_count:
                                result_text += f"\n[MCP image content: {img_count} image(s)]"
                            with lock:
                                step["status"] = "CORTEX_STEP_STATUS_ERROR" if res.get("result", {}).get("isError") else "CORTEX_STEP_STATUS_DONE"
                                step["generic"]["result"] = {"result": result_text}
                                if res.get("result", {}).get("isError"):
                                    step["error"] = {"shortError": result_text}
                                publish(native, [step], [index])
                                reply_step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": f"MCP ok: {result_text}"}}
                                reply_idx = value["numTotalSteps"]; value["trajectory"]["steps"].append(reply_step); value["numTotalSteps"] += 1
                                publish(native, [reply_step], [reply_idx]); value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native)
                        else:
                            with lock:
                                step["status"] = "CORTEX_STEP_STATUS_CANCELED"
                                publish(native, [step], [index])
                                reply_step = {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "Denied"}}
                                reply_idx = value["numTotalSteps"]; value["trajectory"]["steps"].append(reply_step); value["numTotalSteps"] += 1
                                publish(native, [reply_step], [reply_idx]); value["status"] = "CASCADE_RUN_STATUS_IDLE"; publish(native)
                    threading.Thread(target=finish_mcp, daemon=True).start()
                    return
                step["status"]="CORTEX_STEP_STATUS_DONE" if allowed else "CORTEX_STEP_STATUS_CANCELED"
                if "runCommand" in step and allowed:step["runCommand"].update(combinedOutput={"full":"approved fixture"},exitCode=0)
                publish(native,[step],[index])
                response={"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"Approved" if allowed else "Denied"}}
                index=value["numTotalSteps"];value["trajectory"]["steps"].append(response);value["numTotalSteps"]+=1;publish(native,[response],[index]);value["status"]="CASCADE_RUN_STATUS_IDLE";publish(native)
            self.reply(200,{})
        elif method == "ForceStopCascadeTree":
            # Recorded: everything under the conversation is stopped, and all of it is named.
            native=body["conversationId"]
            with lock:
                if native not in cascades:self.reply(404,{"code":"not_found"});return
                stopped=tree(native)
                for one in stopped:
                    if "fixture-root" in cascades[one] and cascades[one]["status"]!=IDLE:stop(one)
                for one in stopped:
                    if "fixture-root" in cascades[one]:tell(one)
            self.reply(200,{"stoppedConversationIds":stopped})
        elif method == "GetCascadeTrajectorySteps":
            with lock:
                value=cascades.get(body["cascadeId"])
                if value is None:self.reply(404,{"code":"not_found"});return
                self.reply(200,{"steps":copy.deepcopy(value["trajectory"]["steps"][body.get("stepOffset",0):])})
        elif method == "CancelCascadeInvocation":
            native=body["cascadeId"]
            fail = home / "fixture-cancel-fails"
            if fail.exists():
                fail.unlink(); self.reply(500, {"code":"unavailable", "message":"private error"}); return
            with lock:
                if "fixture-root" in cascades.get(native,{}):
                    # A subagent between runs has no run to cancel (recorded).
                    if cascades[native]["status"]==IDLE:self.reply(500,{"code":"unknown","message":"executor is not currently running"});return
                    stop(native,body.get("notifyParent",False));self.reply(200,{});return
                # 2.19.1 refuses to cancel a cascade that has already stopped.
                if cascades[native]["status"]=="CASCADE_RUN_STATUS_IDLE":self.reply(500,{"code":"unknown"});return
                cascades[native]["status"]="CASCADE_RUN_STATUS_IDLE";publish(native,termination="USER_CANCELED")
            self.reply(200,{})
        elif method == "StreamAgentStateUpdates":
            native=body["conversationId"]; channel=queue.Queue()
            with lock:
                if native not in cascades: self.reply(404,{"code":"not_found"});return
                subscribers.setdefault(native,[]).append(channel)
                value=cascades[native]
                first={"conversationId":native,"status":value["status"],"mainTrajectoryUpdate":{"stepsUpdate":{"indices":list(range(value["numTotalSteps"])),"steps":value["trajectory"]["steps"],"totalLength":value["numTotalSteps"]}}}
                goal_sections = goal_sections_update(value)
                if goal_sections is not None:
                    first["accumulatedSectionsUpdate"] = goal_sections
                # As recorded: a subscription that begins is told of the subagents still at work.
                working={}
                if not (home / "fixture-omit-subtrajectory-updates").exists():
                    for child in tree(native)[:-1]:
                        known=cascades[child]
                        if fully_idle(child) or (home / "fixture-forget-subagents").exists():continue
                        steps=known["trajectory"]["steps"]
                        working[child]={"metadata":known["fixture-metadata"],"status":known["status"],"fullyIdle":False,
                                        "stepsUpdate":{"indices":[len(steps)-1],"steps":steps[-1:],"totalLength":len(steps)} if steps else {},
                                        "waitingSteps":[{"stepIndex":i,"step":step} for i,step in enumerate(steps) if step["status"]=="CORTEX_STEP_STATUS_WAITING"]}
                if working:first["subtrajectoryUpdates"]=working
                channel.put({"update":first})
                if (home / "fixture-long-conversation").exists():
                    channel.queue[-1]["update"]["padding"]="x"*(20*1024*1024)
            self.send_response(200);self.send_header("Content-Type","application/connect+json");self.send_header("Connection","close");self.end_headers();self.wfile.flush()
            try:
                while True:
                    item=channel.get(timeout=120)
                    terminal = "fixtureStreamError" in item
                    encoded=json.dumps(item["fixtureStreamError"] if terminal else item).encode();frame=struct.pack(">BI",2 if terminal else 0,len(encoded))+encoded
                    self.wfile.write(frame);self.wfile.flush()
                    if terminal: break
            except (BrokenPipeError,ConnectionResetError,queue.Empty):pass
            finally:
                with lock:subscribers[native].remove(channel)
        elif method == "JetboxSubscribeToState":
            config = home / ".gemini" / "config" / "config.json"
            try:
                whole = json.loads(config.read_text() or "{}") if config.is_file() else {}
            except (OSError, ValueError):
                whole = {}
            frames = b""
            for flags, item in [(0, {"userConfig": whole}), (2, {})]:
                encoded = json.dumps(item).encode()
                frames += struct.pack(">BI", flags, len(encoded)) + encoded
            self.send_response(200)
            self.send_header("Content-Type", "application/connect+json")
            self.send_header("Content-Length", str(len(frames)))
            self.end_headers()
            self.wfile.write(frames)
        elif method == "FixtureStream":
            frames = b""
            for flags, item in [(0, {"step": 1}), (0, {"step": 2}), (2, {})]:
                encoded = json.dumps(item).encode()
                frames += struct.pack(">BI", flags, len(encoded)) + encoded
            self.send_response(200)
            self.send_header("Content-Type", "application/connect+json")
            self.send_header("Content-Length", str(len(frames)))
            self.end_headers()
            for offset in range(0, len(frames), 3):
                self.wfile.write(frames[offset:offset + 3])
                self.wfile.flush()
        elif method == "FixtureStreamError":
            encoded = json.dumps({"error": {"code": "permission_denied", "message": "private"}}).encode()
            frame = struct.pack(">BI", 2, len(encoded)) + encoded
            self.send_response(200)
            self.send_header("Content-Type", "application/connect+json")
            self.send_header("Content-Length", str(len(frame)))
            self.end_headers()
            self.wfile.write(frame)
        else:
            self.reply(404, {"code": "unimplemented"})

    def reply(self, status, body):
        raw = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
print(f"listening on random port at {server.server_port} for HTTP", file=sys.stderr, flush=True)
sys.stdin.buffer.read()
server.shutdown()

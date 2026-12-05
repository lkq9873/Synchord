#!/usr/bin/python3
"""Local Grok Build fixture for its folder trust (1.0.46, measured 2026-10-05
with a loopback model, a local measurement).

Never reads credentials or calls a model. A conversation opened (new or
loaded) in a folder that has an `AGENTS.md` and is not trusted is sent
`_x.ai/folder_trust/request` when the client said it can ask. A trust is kept,
as `~/.grok/trusted_folders.toml` is; a rejection is not asked about again by
this process; an error is. Only a conversation Grok begins after the trust
has the folder's instructions: each prompt's reply says whether it has them.
A conversation with no turns is not kept here, so loading one closed fails
(Grok 1.0.46 keeps one, and loads it with what it was built with: Synchord
starts such a conversation on a new one).
"""
import json
import os
import sys
import threading
from pathlib import Path

ROOT = Path(os.environ.get("HOME", "."))
TRUSTED = ROOT / "trusted-folders.json"
# Conversations with turns, kept as Grok's session directory keeps them.
KEPT = ROOT / "grok-sessions.json"
SEND_LOCK = threading.Lock()
interactive = False
sessions = json.loads(KEPT.read_text(encoding="utf-8")) if KEPT.exists() else {}
rejected = set()
asked = {}
counter = 0
requests = 0


def log(name, payload):
    with (ROOT / name).open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(payload) + "\n")


def send(value):
    with SEND_LOCK:
        print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def keep():
    KEPT.write_text(json.dumps({key: dict(value, resident=False) for key, value in sessions.items()
                                if value["turns"] > 0}), encoding="utf-8")


def trusted():
    return set(json.loads(TRUSTED.read_text(encoding="utf-8"))) if TRUSTED.exists() else set()


def configured(cwd):
    return (Path(cwd) / "AGENTS.md").exists()


def ask(session_id, cwd):
    """As 1.0.46 asks, once per folder in flight."""
    if not interactive or not configured(cwd) or cwd in trusted() or cwd in rejected:
        return
    if any(folder == cwd for _, folder in asked.values()):
        return
    global requests
    requests += 1
    request_id = f"trust-{requests}"
    asked[request_id] = (session_id, cwd)
    send({"jsonrpc": "2.0", "id": request_id, "method": "_x.ai/folder_trust/request",
          "params": {"sessionId": session_id, "cwd": cwd, "workspace": cwd, "configKinds": ["instructions"]}})


def opened(frame, session_id, cwd):
    log("grok-opened.jsonl", {"method": frame["method"], "sessionId": session_id})
    reply(frame, {"sessionId": session_id, "models": {"currentModelId": "grok-4.5", "availableModels": [
        {"modelId": "grok-4.5", "name": "Grok 4.5", "_meta": {
            "reasoningEffort": "low", "reasoningEfforts": [{"value": "low", "label": "Low Effort"}]}}]}})
    ask(session_id, cwd)


if "--version" in sys.argv:
    print("grok 1.0.46 (fixture) [stable]")
    sys.exit(0)
if len(sys.argv) >= 2 and sys.argv[1] == "models":
    print("* grok-4.5")
    sys.exit(0)

for line in sys.stdin:
    frame = json.loads(line)
    if "method" not in frame:
        # The client's answer to a trust request.
        session_id, cwd = asked.pop(frame.get("id"), (None, None))
        if session_id is None:
            continue
        outcome = (frame.get("result") or {}).get("outcome") if "result" in frame else "error"
        log("grok-trust.jsonl", {"sessionId": session_id, "outcome": outcome})
        if outcome == "trust":
            TRUSTED.write_text(json.dumps(sorted(trusted() | {cwd})), encoding="utf-8")
        elif outcome == "reject":
            rejected.add(cwd)
        continue
    method = frame["method"]
    params = frame.get("params") or {}
    if method == "initialize":
        meta = (params.get("clientCapabilities") or {}).get("_meta") or {}
        interactive = (meta.get("x.ai/folderTrust") or {}).get("interactive") is True
        log("grok-initialize.jsonl", params)
        reply(frame, {"protocolVersion": 1,
                      "agentCapabilities": {"loadSession": True, "promptCapabilities": {"image": False}},
                      "authMethods": [], "_meta": {"agentVersion": "1.0.46"}})
    elif method == "session/new":
        counter = max([counter] + [int(key.rsplit("-", 1)[1]) for key in sessions]) + 1
        session_id = f"trust-session-{counter}"
        cwd = params.get("cwd") or str(ROOT)
        sessions[session_id] = {"cwd": cwd, "instructions": configured(cwd) and cwd in trusted(),
                                "turns": 0, "resident": True}
        opened(frame, session_id, cwd)
    elif method == "session/load":
        session_id = params.get("sessionId")
        session = sessions.get(session_id)
        if session is None or (session["turns"] == 0 and not session["resident"]):
            send({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32002, "message": "Session not found"}})
            continue
        session["resident"] = True
        opened(frame, session_id, session["cwd"])
    elif method == "session/close":
        if params.get("sessionId") in sessions:
            sessions[params["sessionId"]]["resident"] = False
        reply(frame, {})
    elif method == "_x.ai/commands/list":
        reply(frame, {"availableCommands": []})
    elif method == "session/set_model":
        # As 1.0.46 does after a model change: its own list of its options,
        # the model and the effort, and nothing of the client's.
        # It follows the answer by a moment, once the client has the
        # conversation open.
        effort = (params.get("_meta") or {}).get("reasoningEffort") or "low"
        reply(frame, {"_meta": {"model": {"Ok": params.get("modelId")}}})
        threading.Timer(0.15, send, [{"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": params.get("sessionId"), "update": {
                "sessionUpdate": "config_option_update", "configOptions": [
                    {"id": "model", "name": "Model", "category": "model", "currentValue": params.get("modelId"),
                     "options": [{"value": "grok-4.5", "name": "Grok 4.5"}]},
                    {"id": "reasoning_effort", "name": "Reasoning Effort", "category": "thought_level",
                     "currentValue": effort, "options": [{"value": "low", "name": "Low Effort"}]}]}}}]).start()
    elif method == "session/prompt":
        session_id = params.get("sessionId")
        session = sessions[session_id]
        session["turns"] += 1
        keep()
        prompt_id = f"prompt-{frame['id']}"
        # As Grok runs a prompt: announced, answered, ended, then returned.
        send({"jsonrpc": "2.0", "method": "_x.ai/queue/changed", "params": {
            "sessionId": session_id, "entries": [], "runningPromptId": prompt_id,
            "runningText": "", "runningKind": "prompt"}})
        words = "instructions: yes" if session["instructions"] else "instructions: no"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session_id, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": words}}}})
        send({"jsonrpc": "2.0", "method": "_x.ai/queue/changed", "params": {"sessionId": session_id, "entries": []}})
        send({"jsonrpc": "2.0", "method": "_x.ai/session_notification", "params": {"sessionId": session_id, "update": {
            "sessionUpdate": "turn_completed", "prompt_id": prompt_id, "stop_reason": "end_turn"}}})
        reply(frame, {"stopReason": "end_turn", "_meta": {"totalTokens": 0, "modelId": "grok-4.5",
                                                          "promptId": prompt_id}})
    elif "id" in frame:
        reply(frame, {})

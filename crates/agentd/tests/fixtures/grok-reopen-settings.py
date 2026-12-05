#!/usr/bin/python3
"""ACP fixture for a reopened Grok conversation's settings.

Two models, two efforts, two context windows. `session/set_model` is
remembered on disk, so a later process's `session/load` can report it.
`GROK_FIXTURE_SCENARIO=omit` leaves the effort and `contextWindow` out of
that load. `load-miss` answers the load as an unknown session.

No credentials and no model.
"""
import json
import os
import sys
import threading
from pathlib import Path

ROOT = Path(os.environ.get("HOME", "."))
SCENARIO = os.environ.get("GROK_FIXTURE_SCENARIO", "normal")
STORE = ROOT / "grok-settings.json"
SEND_LOCK = threading.Lock()


def log(name, payload):
    path = ROOT / name
    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(payload) + "\n")
        handle.flush()


def send(value):
    with SEND_LOCK:
        print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def error(frame, message):
    send({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32002, "message": message}})


def load_store():
    if not STORE.exists():
        return {"next": 1, "sessions": {}}
    return json.loads(STORE.read_text(encoding="utf-8"))


def save_store(store):
    STORE.write_text(json.dumps(store), encoding="utf-8")


def blank():
    return {"model": "grok-4.5", "effort": "low", "window": None}


def model_meta(effort, window, include_effort):
    meta = {
        "totalContextTokens": 256000,
        "contextWindows": [256000, 500000],
        "reasoningEfforts": [
            {"value": "low", "label": "Low"},
            {"value": "high", "label": "High"},
        ],
    }
    if include_effort and effort:
        meta["reasoningEffort"] = effort
    if window:
        meta["contextWindow"] = window
    return meta


def payload(session_id, row, omit):
    current = row["model"]
    models = []
    for model_id, name in (("grok-4.5", "Grok 4.5"), ("grok-4.6", "Grok 4.6")):
        if model_id == current:
            models.append({
                "modelId": model_id,
                "name": name,
                "_meta": model_meta(None if omit else row["effort"], None if omit else row["window"], not omit),
            })
        else:
            models.append({
                "modelId": model_id,
                "name": name,
                "_meta": model_meta("low", None, True),
            })
    return {
        "sessionId": session_id,
        "models": {"currentModelId": current, "availableModels": models},
    }


def announce_options(session_id, row):
    # Grok's own list is the model and the effort. The window is not on it.
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": session_id,
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": [
                    {
                        "id": "model",
                        "name": "Model",
                        "category": "model",
                        "currentValue": row["model"],
                        "options": [
                            {"value": "grok-4.5", "name": "Grok 4.5"},
                            {"value": "grok-4.6", "name": "Grok 4.6"},
                        ],
                    },
                    {
                        "id": "reasoning_effort",
                        "name": "Reasoning Effort",
                        "category": "thought_level",
                        "currentValue": row["effort"] or "low",
                        "options": [
                            {"value": "low", "name": "Low"},
                            {"value": "high", "name": "High"},
                        ],
                    },
                ],
            },
        },
    })


if "--version" in sys.argv:
    print("grok 1.0.46 (fixture) [stable]")
    sys.exit(0)
if len(sys.argv) >= 2 and sys.argv[1] == "models":
    print("* grok-4.5")
    sys.exit(0)

log("grok-argv.jsonl", {"argv": sys.argv[1:], "sandbox": os.environ.get("GROK_SANDBOX")})
(ROOT / "grok-pid").write_text(str(os.getpid()), encoding="utf-8")

for line in sys.stdin:
    frame = json.loads(line)
    if "method" not in frame:
        continue
    method = frame["method"]
    params = frame.get("params") or {}
    if method == "initialize":
        prompts = {"embeddedContext": True}
        support = ROOT / "image-input-supported"
        image = json.loads(support.read_text()) if support.exists() else False
        if image is not None:
            prompts["image"] = image
        reply(frame, {
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": True,
                "promptCapabilities": prompts,
            },
            "authMethods": [],
            "_meta": {
                "agentVersion": "1.0.46",
                "modelState": {
                    "availableModels": [
                        {"modelId": "grok-4.5", "name": "Grok 4.5", "_meta": model_meta("low", None, True)},
                        {"modelId": "grok-4.6", "name": "Grok 4.6", "_meta": model_meta("low", None, True)},
                    ]
                },
            },
        })
    elif method == "session/new":
        store = load_store()
        session_id = f"grok-settings-{store['next']}"
        store["next"] += 1
        store["sessions"][session_id] = blank()
        save_store(store)
        log("grok-opened.jsonl", {"method": "session/new", "sessionId": session_id})
        reply(frame, payload(session_id, store["sessions"][session_id], False))
    elif method == "session/load":
        session_id = params.get("sessionId")
        if SCENARIO == "load-miss":
            error(frame, "Session not found")
            continue
        store = load_store()
        row = store["sessions"].get(session_id)
        if row is None:
            error(frame, "Session not found")
            continue
        log("grok-opened.jsonl", {"method": "session/load", "sessionId": session_id, "omit": SCENARIO == "omit"})
        reply(frame, payload(session_id, row, SCENARIO == "omit"))
    elif method == "session/set_model":
        session_id = params.get("sessionId")
        meta = params.get("_meta") or {}
        store = load_store()
        row = store["sessions"].setdefault(session_id, blank())
        if params.get("modelId"):
            row["model"] = params["modelId"]
        if meta.get("reasoningEffort"):
            row["effort"] = meta["reasoningEffort"]
        if meta.get("contextWindow"):
            row["window"] = meta["contextWindow"]
        store["sessions"][session_id] = row
        save_store(store)
        log("grok-models.jsonl", {
            "sessionId": session_id,
            "modelId": params.get("modelId"),
            "effort": meta.get("reasoningEffort"),
            "contextWindow": meta.get("contextWindow"),
        })
        reply(frame, {"_meta": {"model": {"Ok": params.get("modelId")}}})
        threading.Timer(0.05, announce_options, args=(session_id, dict(row))).start()
    elif method == "_x.ai/commands/list":
        reply(frame, {"availableCommands": []})
    elif method == "session/close":
        reply(frame, {})
    elif method == "session/prompt":
        text = ""
        for block in params.get("prompt") or []:
            if isinstance(block, dict):
                text += block.get("text") or ""
        log("grok-prompts.jsonl", {"text": text, "prompt": params.get("prompt")})
        reply(frame, {"stopReason": "end_turn", "_meta": {"totalTokens": 0}})
    else:
        reply(frame, {})

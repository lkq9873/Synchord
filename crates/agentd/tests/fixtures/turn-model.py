#!/usr/bin/python3
"""Native model selection and prompt fixtures. No account or external calls."""
import json
import os
import sys
from pathlib import Path

agent = Path(sys.argv[0]).name
root = Path(os.environ["HOME"])
models = {
    "codex": ["gpt-6-luna", "gpt-6-sol"],
    "claude": ["haiku", "sonnet"],
    "grok": ["grok-4.5", "grok-4.6"],
    "muse": ["muse-spark-1.2", "muse-spark-1.3"],
}[agent]
original, temporary = models
model = original
sticky = root / "sticky-model"
active = None
counter = 0
native = "018f0000-1234-7000-8000-000000000001"
if "--version" in sys.argv:
    print({"codex": "codex-cli 0.171.0", "claude": "2.1.329 (Claude Code)",
           "grok": "grok 1.0.89 [stable]", "muse": "Muse Code 1.4.24"}[agent])
    sys.exit(0)


def record(**row):
    with (root / "native-models").open("a") as out:
        out.write(json.dumps(row) + "\n")


def send(**frame):
    print(json.dumps(frame), flush=True)


def reply(frame, result):
    if "id" in frame:
        send(jsonrpc="2.0", id=frame["id"], result=result)


def notify(method, **params):
    send(jsonrpc="2.0", method=method, params=params)


def error(frame):
    send(jsonrpc="2.0", id=frame["id"], error={"code": -32000, "message": "test refusal"})


def grok_catalog():
    return {"currentModelId": model, "availableModels": [
        {"modelId": name, "name": name, "_meta": {"reasoningEffort": "low",
         "reasoningEfforts": [{"value": "low", "label": "Low"}]}} for name in models
    ]}


def terminal(status):
    global active
    if agent == "codex":
        notify("turn/completed", threadId=native, turn={"id": active, "status": status})
    elif agent == "muse":
        notify("turn/completed", sessionId=native, turnId=active, terminal=status)
    elif agent == "claude":
        send(type="result", subtype="exit" if status == "failed" else "success",
             is_error=status == "failed", result="OK")
    elif status == "failed":
        error(active)
    else:
        reply(active, {"stopReason": "cancelled" if status == "cancelled" else "end_turn"})
    active = None


def choose(value):
    global model
    record(select=value)
    if value == original and (root / "refuse-restoration").exists():
        return False
    model = value
    if agent != "claude":
        sticky.write_text(model)
    return True


for line in sys.stdin:
    frame = json.loads(line)
    method, params = frame.get("method"), frame.get("params", {})
    if agent == "claude":
        if frame.get("type") == "control_request":
            req = frame["request"]
            subtype = req.get("subtype")
            result, ok = {}, True
            if subtype in ("initialize", "list_models"):
                result = {"models": [{"value": name, "displayName": name} for name in models]}
            elif subtype == "set_model":
                ok = choose(req["model"])
            elif subtype == "interrupt":
                terminal("cancelled")
            response = {"request_id": frame["request_id"], "subtype": "success", "response": result}
            if not ok:
                response.update(subtype="error", error="test refusal")
            send(type="control_response", response=response)
            continue
        if frame.get("type") != "user":
            continue
        active = frame.get("uuid")
        prompt = frame["message"]["content"]
    elif method == "initialize":
        if agent == "grok":
            reply(frame, {"protocolVersion": 1, "agentCapabilities": {"loadSession": True},
                          "_meta": {"agentVersion": "1.0.89", "modelState": grok_catalog()}})
        elif agent == "muse":
            reply(frame, {"schema": {"version": 1}, "serverInfo": {"name": "muse", "version": "1.4.24"}})
        else:
            reply(frame, {"userAgent": "fixture"})
        continue
    elif method in ("thread/start", "thread/resume"):
        model = sticky.read_text() if method == "thread/resume" and sticky.exists() else params.get("model", original)
        reply(frame, {"thread": {"id": native, "status": {"type": "idle"}}, "model": model,
                      "approvalPolicy": "never", "approvalsReviewer": "user",
                      "sandbox": {"type": "dangerFullAccess"}})
        continue
    elif method in ("session/new", "session/load"):
        if method == "session/load" and sticky.exists():
            model = sticky.read_text()
        reply(frame, {"sessionId": native, "models": grok_catalog()})
        continue
    elif method in ("session/start", "session/resume"):
        reported = params.get("modelId") or original
        model = sticky.read_text() if method == "session/resume" and sticky.exists() else reported
        reply(frame, {"session": {"sessionId": native, "modelId": reported, "providerId": "meta",
                      "approvalMode": {"mode": "promptUnmatched"}}, "viewCursor": ""})
        continue
    elif method == "model/list":
        if agent == "muse":
            reply(frame, {"providerId": "meta", "source": "providerCatalog",
                          "models": [{"modelId": name, "displayLabel": name} for name in models]})
        else:
            reply(frame, {"data": [{"model": name, "displayName": name,
                          "defaultReasoningEffort": "low", "supportedReasoningEfforts": [
                          {"reasoningEffort": "low"}]} for name in models]})
        continue
    elif method in ("session/set_model", "session/setModel", "thread/settings/update"):
        picked = params.get("modelId") or params.get("model", {}).get("modelId")
        picked = picked or params.get("collaborationMode", {}).get("settings", {}).get("model")
        if picked and not choose(picked):
            error(frame)
            continue
        if method == "session/setModel":
            notify("session/modelChanged", sessionId=native, modelId=model, providerId="meta")
        elif method == "session/set_model":
            notify("session/update", sessionId=native, update={
                "sessionUpdate": "config_option_update", "configOptions": [{
                    "id": "model", "name": "Model", "category": "model", "currentValue": model,
                    "options": [{"value": name, "name": name} for name in models],
                }, {
                    "id": "reasoning_effort", "name": "Reasoning effort", "category": "thought_level",
                    "currentValue": "low", "options": [{"value": "low", "name": "Low"}],
                }]
            })
        reply(frame, {"status": "accepted"})
        continue
    elif method in ("turn/interrupt", "session/cancel"):
        reply(frame, {})
        if active:
            terminal("interrupted" if agent == "codex" else "cancelled")
        continue
    elif method == "session/prompt":
        prompt = params["prompt"][0]["text"]
        active = frame
    elif method == "turn/start":
        prompt = params["input"][0]["text"]
        counter += 1
        if agent == "codex":
            model = params["collaborationMode"]["settings"]["model"]
            assert params["model"] == model
            sticky.write_text(model)
            active = f"turn-{counter}"
            reply(frame, {"turn": {"id": active, "status": "inProgress"}})
            notify("turn/started", threadId=native, turn={"id": active, "status": "inProgress"})
        else:
            active = params["commandId"]
            notify("turn/started", sessionId=native, turnId=active)
            reply(frame, {"turnId": active, "disposition": "started", "status": "accepted"})
    else:
        reply(frame, {})
        continue
    record(prompt=prompt, model=model)
    if prompt == "exit":
        sys.exit(0)
    if prompt != "hold":
        terminal("failed" if prompt == "fail" else "completed")

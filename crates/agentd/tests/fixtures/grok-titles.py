#!/usr/bin/python3
"""ACP stand-in for Grok Build's own conversation title and its account.

A prompt names what happens to the title, as 1.0.50 was measured to do it: the title goes into the session's
`summary.json` as `generated_title`, with `title_is_manual` only after a
rename, and `session_info_update` announces the text and nothing else.

  generated    recorded and announced during the turn
  renamed      the same, as the person's own (`title_is_manual`)
  unannounced  recorded only
  late         the turn ends first; then the announcement, then the record

`GROK_FIXTURE_SCENARIO` says what `_x.ai/auth/info` answers: `signed-in`
or `api-key`. No credentials and no model.
"""
import json
import os
import sys
import threading
from pathlib import Path

ROOT = Path(os.environ.get("HOME", "."))
SCENARIO = os.environ.get("GROK_FIXTURE_SCENARIO", "signed-in")
SEND_LOCK = threading.Lock()
MODELS = {
    "currentModelId": "grok-4.5",
    "availableModels": [{"modelId": "grok-4.5", "name": "Grok 4.5", "_meta": {"totalContextTokens": 256000}}],
}


def send(value):
    with SEND_LOCK:
        print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def record(session_id, title, manual=False):
    directory = ROOT / ".grok" / "sessions" / "fixture-workspace" / session_id
    directory.mkdir(parents=True, exist_ok=True)
    summary = {"generated_title": title, "session_summary": "Fixture session summary"}
    if manual:
        summary["title_is_manual"] = True
    scratch = directory / "summary.json.tmp"
    scratch.write_text(json.dumps(summary), encoding="utf-8")
    scratch.replace(directory / "summary.json")


def announce(session_id, title):
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": session_id, "update": {"sessionUpdate": "session_info_update", "title": title}},
    })


if "--version" in sys.argv:
    print("grok 1.0.50 (fixture) [stable]")
    sys.exit(0)
if len(sys.argv) >= 2 and sys.argv[1] == "models":
    print("* grok-4.5")
    sys.exit(0)

for line in sys.stdin:
    frame = json.loads(line)
    if "method" not in frame or "id" not in frame:
        continue
    method = frame["method"]
    params = frame.get("params") or {}
    if method == "initialize":
        reply(frame, {
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": True,
                "promptCapabilities": {"image": False, "embeddedContext": True},
            },
            "authMethods": [],
            "_meta": {"agentVersion": "1.0.50", "modelState": {"availableModels": MODELS["availableModels"]}},
        })
    elif method == "session/new":
        with (ROOT / "grok-new.jsonl").open("a", encoding="utf-8") as kept:
            kept.write(json.dumps(params) + "\n")
        reply(frame, {"sessionId": "grok-title-1", "models": MODELS})
    elif method == "session/load":
        with (ROOT / "grok-load.jsonl").open("a", encoding="utf-8") as kept:
            kept.write(json.dumps(params) + "\n")
        reply(frame, {"models": MODELS})
    elif method == "session/prompt":
        session_id = params.get("sessionId")
        said = "".join(block.get("text") or "" for block in params.get("prompt") or [] if isinstance(block, dict))
        if "generated" in said:
            record(session_id, "Fixture session title")
            announce(session_id, "Fixture session title")
        elif "renamed" in said:
            record(session_id, "Person given title", manual=True)
            announce(session_id, "Person given title")
        elif "unannounced" in said:
            record(session_id, "Quietly recorded title")
        elif "late" in said:
            threading.Timer(0.2, announce, args=(session_id, "Late session title")).start()
            threading.Timer(0.6, record, args=(session_id, "Late session title")).start()
        reply(frame, {"stopReason": "end_turn", "_meta": {"totalTokens": 0}})
    elif method == "_x.ai/auth/info":
        if SCENARIO == "api-key":
            reply(frame, {"email": None, "methodId": "xai.api_key", "firstName": None, "teamId": None})
        else:
            reply(frame, {
                "email": "person@example.invalid", "methodId": "cached_token",
                "firstName": "Person", "teamId": "team-1", "principalId": "user-1",
            })
    elif method == "_x.ai/commands/list":
        reply(frame, {"availableCommands": []})
    else:
        reply(frame, {})

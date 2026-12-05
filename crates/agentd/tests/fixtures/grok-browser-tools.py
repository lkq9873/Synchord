#!/usr/bin/python3
"""Local Grok ACP fixture for Synchord's session MCP tools. Never reads
credentials or calls a model. Given MCP servers in `session/new` or
`session/load`, a prompt starts one as Grok would, lists its tools and calls
it once, then reports what came back."""
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(os.environ.get("HOME", "."))
servers = {}
started = 0
TEAM = "synchord_team"


def log(name, payload):
    with (ROOT / name).open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(payload) + "\n")


def send(value):
    print(json.dumps(value), flush=True)


def reply(frame, result):
    send({"jsonrpc": "2.0", "id": frame["id"], "result": result})


def notify(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def models():
    return {"currentModelId": "grok-4.5", "availableModels": [{"modelId": "grok-4.5", "name": "Grok 4.5",
            "_meta": {"reasoningEffort": "low", "reasoningEfforts": [{"value": "low", "label": "Low Effort"}]}}]}


def call_mcp(server, tool, arguments):
    """Starts the server as the session was given it and speaks MCP to it."""
    env = dict(os.environ)
    env.update({pair["name"]: pair["value"] for pair in server.get("env", [])})
    child = subprocess.Popen([server["command"], *server.get("args", [])], env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, text=True)
    def request(ident, method, params):
        child.stdin.write(json.dumps({"jsonrpc": "2.0", "id": ident, "method": method, "params": params}) + "\n")
        child.stdin.flush()
        while True:
            answer = json.loads(child.stdout.readline())
            if answer.get("id") == ident:
                return answer
    request(1, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "grok", "version": "0"}})
    child.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
    child.stdin.flush()
    tools = request(2, "tools/list", {})
    called = request(3, "tools/call", {"name": tool, "arguments": arguments})
    child.stdin.close()
    # Exit is the signal, not a slack of ten seconds. A loaded machine can
    # take longer than that to finish the server; the test's hang bound is
    # what stops a server that never exits.
    child.wait()
    return tools, called


def probe_idle_team(session, phase):
    for server in servers.get(session, []):
        if server["name"] == TEAM:
            tools, called = call_mcp(server, TEAM, {"action": "list"})
            log("grok-team-idle.jsonl", {"phase": phase, "tools": [tool["name"] for tool in tools["result"]["tools"]],
                                         "result": called["result"]})


for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get("method")
    params = frame.get("params") or {}
    if method == "initialize":
        reply(frame, {"protocolVersion": 1, "agentCapabilities": {"loadSession": True,
              "promptCapabilities": {"image": False, "audio": False, "embeddedContext": True}},
              "authMethods": [], "_meta": {"agentVersion": "1.0.41", "availableCommands": []}})
    elif method in ("session/new", "session/load"):
        session = params.get("sessionId")
        if session is None:
            started += 1
            session = f"grok-browser-session-{os.getpid()}-{started}"
        servers[session] = params.get("mcpServers") or []
        log("grok-browser-sessions.jsonl", {"method": method, "sessionId": session, "pid": os.getpid(),
            "servers": [{"name": s.get("name"), "command": s.get("command"), "args": s.get("args"),
                         "env": sorted(pair["name"] for pair in s.get("env", []))} for s in servers[session]]})
        probe_idle_team(session, "open")
        reply(frame, {"sessionId": session, "models": models()})
    elif method == "session/close":
        servers.pop(params["sessionId"], None)
        reply(frame, {"_meta": {"x.ai/closeOutcome": "closed"}})
    elif method == "_x.ai/session/rename":
        if params.get("title") == "Probe idle team":
            probe_idle_team(params["sessionId"], "idle")
        reply(frame, {"success": True})
    elif method == "_x.ai/commands/list":
        reply(frame, {"availableCommands": []})
    elif method in ("session/set_model", "session/set_config_option", "session/set_mode"):
        reply(frame, {})
    elif method == "session/prompt":
        session = params["sessionId"]
        asked = "".join(block.get("text", "") for block in params.get("prompt", []) if isinstance(block, dict))
        if asked == "List the team roster.":
            tool, arguments = TEAM, {"action": "list"}
        elif "window" in asked:
            tool, arguments = "synchord_windows", {"action": "list"}
        else:
            tool = "synchord_browser"
            arguments = {"action": "screenshot" if "screenshot" in asked else "inspect"}
        given = [s for s in servers.get(session, []) if s.get("name") == tool]
        if given:
            # As Grok 1.0.41 reports it: the arguments wrapped, and the end
            # by the tool's name alone.
            notify("session/update", {"sessionId": session, "update": {"sessionUpdate": "tool_call",
                   "toolCallId": "call-browser-1", "title": f"{tool}__{tool}", "status": "pending",
                   "rawInput": {"variant": "UseTool", "tool_name": f"{tool}__{tool}",
                                "tool_input": arguments}}})
            tools, called = call_mcp(given[0], tool, arguments)
            log("grok-browser-calls.jsonl", {"tools": [t["name"] for t in tools["result"]["tools"]],
                                              "result": called.get("result")})
            notify("session/update", {"sessionId": session, "update": {"sessionUpdate": "tool_call_update",
                   "toolCallId": "call-browser-1", "title": f"{tool}__{tool}", "status": "completed"}})
            text = (called.get("result") or {}).get("content", [{}])[0].get("text", "")
        else:
            text = "no " + tool
        notify("session/update", {"sessionId": session, "update": {"sessionUpdate": "agent_message_chunk",
               "content": {"type": "text", "text": text}}})
        reply(frame, {"stopReason": "end_turn"})
    elif method in ("session/cancel",):
        pass
    elif "id" in frame:
        reply(frame, {})

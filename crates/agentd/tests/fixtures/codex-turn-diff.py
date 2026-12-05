#!/usr/bin/python3
"""Isolated app-server fixture for recorded turn diffs. No vendor access."""
import json
import os
from pathlib import Path
import sys
import threading
import time

if "--version" in sys.argv:
    print("codex-cli 0.153.4")
    sys.exit(0)

root = Path(os.environ["HOME"])
thread_id = "fixture-diff-thread"
turn_id = None
turn_number = 0
lock = threading.Lock()
stopped = threading.Event()
workspace = root / "workspace"
first = "diff --git a/src/greet.ts b/src/greet.ts\n--- a/src/greet.ts\n+++ b/src/greet.ts\n@@ -1 +1 @@\n-export const greet = () => 'Hello';\n+export const greet = (name: string) => `Hello, ${name}!`;\n"
final = first + "diff --git a/src/greet.test.ts b/src/greet.test.ts\nnew file mode 100644\n--- /dev/null\n+++ b/src/greet.test.ts\n@@ -0,0 +1,3 @@\n+import { greet } from './greet';\n+\n+expect(greet('Ada')).toBe('Hello, Ada!');\ndiff --git a/docs/old-guide.md b/docs/guide.md\nsimilarity index 100%\nrename from docs/old-guide.md\nrename to docs/guide.md\n"


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})


def notify(method, **params):
    send({"jsonrpc": "2.0", "method": method, "params": {"threadId": thread_id, "turnId": turn_id, **params}})


def work(empty):
    # Let turn/start's response bind the native turn ID before negative cases.
    time.sleep(.1)
    notify("turn/diff/updated", diff=first)
    notify("turn/diff/updated", threadId="wrong-thread", diff="MUST NOT SHOW WRONG THREAD")
    notify("turn/diff/updated", turnId="wrong-turn", diff="MUST NOT SHOW WRONG TURN")
    for _ in range(12000):
        if stopped.is_set():
            return
        if (root / "release-diff").exists():
            break
        time.sleep(.05)
    else:
        return
    if not empty:
        (workspace / "src").mkdir(parents=True, exist_ok=True)
        (workspace / "docs").mkdir(parents=True, exist_ok=True)
        (workspace / "src/greet.ts").write_text("export const greet = (name: string) => `Hello, ${name}!`;\n")
        (workspace / "src/greet.test.ts").write_text("import { greet } from './greet';\n\nexpect(greet('Ada')).toBe('Hello, Ada!');\n")
        (workspace / "docs/guide.md").write_text("# Greeting example\n")
    notify("turn/diff/updated", diff="" if empty else final)
    notify("item/agentMessage/delta", delta="Updated the greeting, added a test, and renamed the guide. This is a local protocol fixture." if not empty else "Reverted this turn's edits.")
    notify("turn/completed", turn={"id": turn_id, "status": "completed"})
    notify("turn/diff/updated", diff="MUST NOT SHOW AFTER COMPLETION")


for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if method == "initialize":
        reply(request, {"userAgent": "Synchord local diff fixture"})
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture (no model call)", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method in ("thread/start", "thread/resume"):
        workspace = Path(request.get("params", {}).get("cwd", str(workspace)))
        reply(request, {"thread": {"id": thread_id}})
    elif method == "turn/start":
        turn_number += 1
        turn_id = f"fixture-diff-turn-{turn_number}"
        stopped.clear()
        reply(request, {"turn": {"id": turn_id}})
        notify("turn/started", turn={"id": turn_id, "items": [], "status": "inProgress"})
        prompt = " ".join(item.get("text", "") for item in request.get("params", {}).get("input", []))
        threading.Thread(target=work, args=("empty" in prompt,), daemon=True).start()
    elif method == "turn/interrupt":
        stopped.set()
        reply(request, {})
        notify("turn/completed", turn={"id": turn_id, "status": "interrupted"})
    elif "id" in request:
        reply(request, {})

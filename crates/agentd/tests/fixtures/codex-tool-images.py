#!/usr/bin/python3
"""Local image-output protocol fixture; no model, network or account access."""
import base64
import json
import random
import struct
import sys
import threading
import time
import zlib

if "--version" in sys.argv:
    print("codex-cli 0.153.4")
    sys.exit(0)

def png():
    # Valid RGB PNG larger than a journal event (1 MiB), with bounded dimensions.
    width, height = 800, 480
    rng = random.Random(42)
    pixels = b"".join(b"\0" + rng.randbytes(width * 3) for _ in range(height))
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b"")

image = base64.b64encode(png()).decode()
thread_id = "fixture-image-thread"
# Several conversations may share one app-server, each thread with its own id.
started = 0
turn_id = "fixture-image-turn"
wait_for_cancel = False
lock = threading.Lock()

def send(value):
    with lock:
        print(json.dumps(value), flush=True)

def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})

def notify(method, **params):
    send({"jsonrpc": "2.0", "method": method, "params": {"threadId": thread_id, "turnId": turn_id, **params}})

def image_block():
    return {"type": "image", "mimeType": "image/png", "data": image}

def work():
    time.sleep(.15)
    item = {"type": "mcpToolCall", "id": "mcp-images", "server": "local-fixture", "tool": "image_results", "status": "completed",
            "arguments": {"fixture": True}, "result": {"content": [
                {"type": "text", "text": "A local diagnostic image with explicit unavailable results."}, image_block(),
                {"type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zy8+"},
                {"type": "image", "mimeType": "image/png", "data": "!invalid!"},
                {"type": "image", "mimeType": "image/png", "data": "A" * (5 * 1024 * 1024 // 3 * 4 + 8)},
            ]}}
    notify("item/completed", threadId="foreign-thread", item=item)
    notify("item/completed", turnId="foreign-turn", item=item)
    notify("item/started", item={**item, "status": "inProgress"})
    notify("item/completed", item=item)
    notify("item/completed", item={"type": "dynamicToolCall", "id": "dynamic-images", "tool": "local_image", "status": "completed", "success": True,
        "contentItems": [{"type": "inputText", "text": "The image below came from a data URL."},
                         {"type": "inputImage", "imageUrl": "data:image/png;base64," + image},
                         {"type": "inputImage", "imageUrl": "https://example.invalid/never-fetch.png"}]})
    notify("item/completed", item={"type": "mcpToolCall", "id": "image-limit", "server": "local-fixture", "tool": "many_images", "status": "completed",
        "result": {"content": [image_block() for _ in range(6)]}})
    notify("item/agentMessage/delta", delta="Tool images are recorded. Expand a tool, then select an image to view it. This uses only a local simulator.")
    if not wait_for_cancel:
        notify("turn/completed", turn={"id": turn_id, "status": "completed"})
        notify("item/completed", item=item)

for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if method == "initialize":
        reply(request, {"userAgent": "Synchord local image fixture"})
    elif method == "model/list":
        reply(request, {"data": [{"model": "fixture", "displayName": "Local fixture (no model call)", "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]})
    elif method in ("thread/start", "thread/resume"):
        if method == "thread/resume":
            thread = request.get("params", {}).get("threadId", "fixture-image-thread")
        else:
            started += 1
            thread = "fixture-image-thread" if started == 1 else f"fixture-image-thread-{started}"
        reply(request, {"thread": {"id": thread}})
    elif method == "turn/start":
        thread_id = request.get("params", {}).get("threadId", thread_id)
        reply(request, {"turn": {"id": turn_id}})
        notify("turn/started", turn={"id": turn_id, "items": [], "status": "inProgress"})
        threading.Thread(target=work, daemon=True).start()
    elif method == "turn/interrupt":
        reply(request, {})
        notify("turn/completed", turn={"id": turn_id, "status": "interrupted"})
    elif "id" in request:
        reply(request, {})

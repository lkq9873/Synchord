#!/usr/bin/python3
"""A `muse serve` answering Synchord's account check, as Muse 1.3.0 does.

The test writes its scenario over SCENARIO: `account` is `account/read`'s
answer, or null for a Muse without the method; `usage` is what the host has
observed, if anything. `account/read` needs the experimental opt-in, as it
does on 1.3.0. Each run adds its pid to `native.pids` beside this file.
"""
import json
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
SCENARIO = json.loads(r'''__SCENARIO__''')
assert sys.argv[1:] == ["serve"], sys.argv
assert os.environ.get("MUSE_NO_AUTO_UPDATE") == "1"
with open(os.path.join(here, "native.pids"), "a") as output:
    output.write(f"{os.getpid()}\n")


def answer(request, result=None, error=None):
    body = {"error": error} if error else {"result": result}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], **body}), flush=True)


experimental = False
for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if "id" not in request:
        continue
    if method == "initialize":
        # MSP ClientInfo.name: a machine identifier; hyphens are invalid.
        assert "-" not in request["params"]["clientInfo"]["name"]
        experimental = request["params"].get("capabilities", {}).get("experimentalApi") is True
        answer(request, {"schema": {"version": 1}, "serverInfo": {"name": "muse", "version": "1.3.0"},
                         "experimentalApi": experimental})
    elif method == "account/read" and SCENARIO.get("account") is not None and experimental:
        answer(request, SCENARIO["account"])
    elif method == "account/read":
        answer(request, error={"code": -32601, "message": "account/read requires experimentalApi capability"})
    elif method == "usage/read":
        answer(request, {"usage": SCENARIO["usage"]} if SCENARIO.get("usage") else {})
    else:
        answer(request, error={"code": -32601, "message": f"unexpected {method}"})

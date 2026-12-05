#!/usr/bin/python3
"""A `muse` stand-in that holds a session's root set as Muse Code 1.4.24
was measured to (review round 14, real binary, echo provider, isolated
home; the set read from Muse's own `session.jsonl`):

- `session/start.workspaceRoots` sets it (omitted: the workspace alone);
- `turn/start.workspaceRoots` REPLACES it and it then holds for the turns
  after; omitted means unchanged;
- `session/resume` naming no roots resumes with the latest recorded set.

The set is kept in a file beside the stand-in so a second host resumes
with it. Every turn answers the set the session holds."""
import json
import os
import sys

argv = sys.argv[1:]
if '--disable-shell' in argv: sys.exit(0)
if '--version' in argv:
    print('Muse Code 1.4.24 (1.4.24-R9131.1)')
    sys.exit(0)

native = 'muse-roots-session'
record = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'muse-roots.json')


def held():
    try:
        with open(record) as file:
            return json.load(file)
    except (OSError, ValueError):
        return None


def hold(roots):
    with open(record, 'w') as file:
        json.dump(roots, file)


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


session = {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                       'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''}

for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.24'},
                  'grantedCapabilities': []})
    elif m == 'session/start':
        hold(p.get('workspaceRoots') or [p.get('workspaceRoot')])
        reply(q, session)
    elif m == 'session/resume':
        if 'workspaceRoots' in p:
            hold(p['workspaceRoots'])
        reply(q, session)
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'turn/start':
        if 'workspaceRoots' in p:
            hold(p['workspaceRoots'])
        turn = p['commandId']
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn, 'disposition': 'started', 'startedNewTurn': True})
        item = {'itemId': 'msg-1', 'kind': 'agentMessage', 'turnId': turn, 'status': 'completed', 'revision': 1,
                'text': 'holds:' + json.dumps(held()), 'messagePhase': 'finalAnswer'}
        notify('item/completed', {'item': item})
        notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

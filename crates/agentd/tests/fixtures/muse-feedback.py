#!/usr/bin/python3
"""A `muse serve` stand-in for `/feedback`: `feedback/submit` answers as
Muse Code 1.4.24's schema describes (a locally written bundle, nothing
uploaded) and keeps the parameters it was sent beside the workspace, so
a test can prove the confirmed submit sent what the preview showed."""
import json
import os
import sys

if '--disable-shell' in sys.argv: sys.exit(0)

if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.24 (1.4.24-R9131.1)')
    sys.exit(0)

native = 'muse-feedback-session'
workspace = ['.']


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    if m == 'initialize':
        asked = p.get('capabilities', {}).get('requestedCapabilities', [])
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.24'},
                  'grantedCapabilities': [c for c in asked if c in ('userShell', 'feedback', 'sessionMcp')]})
    elif m == 'session/start':
        workspace[0] = p['workspaceRoot']
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'feedback/submit':
        with open(os.path.join(workspace[0], '.muse-feedback-last.json'), 'w') as f:
            json.dump(p, f)
        reply(q, {'bundlePath': '/tmp/muse-feedback-fixture/bundle.zip',
                  'outcome': 'recorded',
                  'sessionRecordAttached': bool(p.get('attachSessionRecord')),
                  'sessionRecordTruncated': False})
    elif m == 'turn/start':
        turn = p['commandId']
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn, 'disposition': 'started', 'startedNewTurn': True})
        notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

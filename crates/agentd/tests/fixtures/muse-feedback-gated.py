#!/usr/bin/python3
"""A `muse serve` stand-in for `/feedback` that answers as the installed
Muse Code 1.4.24 binary did (review round 14: isolated home, no sign-in,
echo provider, the host inside a network namespace with no interface, so
nothing could be uploaded):

- `initialize` grants the capabilities asked for (`userShell`, `feedback`
  and `sessionMcp` among those it knows);
- `feedback/submit` on a connection that did not ask for `feedback` is
  refused `-32010 capabilityRequired`;
- `attachSessionRecord` without `withFiles` is refused `-32602`;
- otherwise the bundle is written locally and the receipt says how the
  upload went (`noCredential` there)."""
import json
import os
import sys

if '--disable-shell' in sys.argv: sys.exit(0)

if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.24 (1.4.24-R9131.1)')
    sys.exit(0)

native = 'muse-feedback-session'
granted = []


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def refuse(q, code, message, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'error': {'code': code, 'message': message, 'data': data}})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    if m == 'initialize':
        asked = p.get('capabilities', {}).get('requestedCapabilities', [])
        granted[:] = [c for c in asked if c in ('userShell', 'feedback', 'sessionMcp')]
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.24'},
                  'grantedCapabilities': list(granted)})
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'feedback/submit':
        if 'feedback' not in granted:
            refuse(q, -32010, 'feedback/submit requires the feedback capability',
                   {'capability': 'feedback', 'kind': 'capabilityRequired', 'retryable': False})
        elif p.get('attachSessionRecord') and not p.get('withFiles'):
            refuse(q, -32602,
                   'Invalid params: feedback/submit attachSessionRecord requires withFiles and a bug/badResult classification',
                   {'kind': 'invalidParams', 'retryable': False})
        else:
            reply(q, {'bundlePath': os.path.join(os.getcwd(), 'feedback-1.md'),
                      'outcome': 'noCredential',
                      'sessionRecordAttached': bool(p.get('attachSessionRecord')),
                      'sessionRecordTruncated': False})
    elif m == 'turn/start':
        turn = p['commandId']
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn, 'disposition': 'started', 'startedNewTurn': True})
        notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

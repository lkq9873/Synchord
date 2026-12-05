#!/usr/bin/python3
"""A `muse serve` stand-in for an empty conversation moved to another
folder (Muse Code 1.4.24, measured in an isolated home): a session that
has taken no turn is held only under its first folder, so `session/resume`
naming another `workspaceRoot` is refused `sessionNotFound` (-32020),
while one that has taken a turn resumes there. State shared between the
stand-in's hosts lives beside the workspaces it is given."""
import json
import os
import sys

if '--disable-shell' in sys.argv: sys.exit(0)

if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.24 (1.4.24-R9131.1)')
    sys.exit(0)

native = 'muse-empty-session'
counter = [0]
current = {}


def state_path(workspace):
    return os.path.join(os.path.dirname(os.path.abspath(workspace)), '.muse-empty-state.json')


def load(workspace):
    try:
        with open(state_path(workspace)) as f:
            return json.load(f)
    except Exception:
        return {}


def save(workspace, state):
    with open(state_path(workspace), 'w') as f:
        json.dump(state, f)


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def refuse(q):
    send({'jsonrpc': '2.0', 'id': q['id'], 'error': {
        'code': -32020, 'message': 'session not found',
        'data': {'kind': 'sessionNotFound', 'retryable': False}}})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    if m == 'initialize':
        requested = p.get('capabilities', {}).get('requestedCapabilities', [])
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.24'},
                  'grantedCapabilities': [c for c in requested if c == 'userShell']})
    elif m == 'session/start':
        workspace = p['workspaceRoot']
        state = load(workspace)
        counter[0] = state.get('next', 1)
        native = f'muse-empty-session-{counter[0]}'
        state[native] = {'workspaceRoot': workspace, 'turns': 0}
        state['next'] = counter[0] + 1
        save(workspace, state)
        current.update(id=native, workspace=workspace)
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'session/resume':
        workspace = p.get('workspaceRoot')
        record = load(workspace or os.getcwd()).get(p['sessionId'])
        if record is None or (record['turns'] == 0 and workspace != record['workspaceRoot']):
            refuse(q)
            continue
        native = p['sessionId']
        current.update(id=native, workspace=record['workspaceRoot'])
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'turn/start':
        if current:
            state = load(current['workspace'])
            if current['id'] in state:
                state[current['id']]['turns'] += 1
                save(current['workspace'], state)
        turn = p['commandId']
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn, 'disposition': 'started', 'startedNewTurn': True})
        item = {'itemId': 'msg-1', 'kind': 'agentMessage', 'turnId': turn, 'status': 'completed', 'revision': 1,
                'text': 'fixture answer', 'messagePhase': 'finalAnswer'}
        notify('item/completed', {'item': item})
        notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

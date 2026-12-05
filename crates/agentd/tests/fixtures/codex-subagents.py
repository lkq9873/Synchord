#!/usr/bin/python3
"""A Codex app-server stand-in for a turn that spawns a subagent, as installed
Codex 0.155.1 reported it offline on 2026-09-24
(a local measurement): the parent's own items -- v1's
`collabAgentToolCall` spawn and wait, or v2's `subAgentActivity` started and
completed around a `wait` without states -- and the child thread's own turn,
deltas, items and token reading, all sent to the client that holds the
parent. MULTI_AGENT=v2 selects the v2 tools (gpt-6-astra, gpt-5.6-sol/terra).
A prompt of `hold` starts a turn that runs until it is interrupted. Each
thread/start gets its own thread, as several conversations share one
app-server. Runs no model.
"""
import json
import os
from pathlib import Path
import sys

root = Path(os.environ['HOME'])
args = sys.argv[1:]
parent = 'parent-thread'
child = 'child-thread'
# Several conversations may share one app-server, each thread with its own id.
started = 0
v2 = os.environ.get('MULTI_AGENT') == 'v2'
folder_tests = os.environ.get('SESSION_FOLDERS')
environments = {}

if '--version' in args:
    print('0.155.1-fixture')
    sys.exit(0)


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})


def collab(item_id, tool, states, completed, prompt=None):
    item = {'type': 'collabAgentToolCall', 'id': item_id, 'tool': tool, 'status': 'completed' if completed else 'inProgress',
            'senderThreadId': parent, 'receiverThreadIds': [child], 'prompt': prompt, 'agentsStates': states}
    notify('item/completed' if completed else 'item/started', {'threadId': parent, 'turnId': 'parent-turn', 'item': item})


def activity(item_id, kind):
    item = {'type': 'subAgentActivity', 'id': item_id, 'kind': kind, 'agentThreadId': child, 'agentPath': '/root/counter'}
    for method in ('item/started', 'item/completed'):
        notify(method, {'threadId': parent, 'turnId': 'parent-turn', 'item': item})


def usage(thread, turn, total):
    notify('thread/tokenUsage/updated', {'threadId': thread, 'turnId': turn, 'tokenUsage': {
        'total': {'totalTokens': total, 'inputTokens': total, 'cachedInputTokens': 0, 'outputTokens': 0, 'reasoningOutputTokens': 0},
        'last': {'totalTokens': total, 'inputTokens': total, 'cachedInputTokens': 0, 'outputTokens': 0, 'reasoningOutputTokens': 0},
        'modelContextWindow': 1000}})


with (root / 'calls.jsonl').open('a') as log:
    log.write(json.dumps({'argv': args}) + '\n')
for line in sys.stdin:
    q = json.loads(line)
    with (root / 'calls.jsonl').open('a') as log:
        log.write(json.dumps({'request': q}) + '\n')
    m, p = q.get('method'), q.get('params', {})
    if m == 'initialize':
        reply(q, {'userAgent': 'fixture'})
    elif m == 'model/list':
        ordinary = {'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low',
                    'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}
        fast = {'id': 'priority', 'name': 'Fast', 'description': 'Fast speed'}
        ultra = {'id': 'ultrafast', 'name': 'Ultrafast', 'description': 'The catalog describes this tier'}
        models = [ordinary]
        if os.environ.get('SPEED_CATALOG'):
            models = [dict(ordinary, isDefault=True, serviceTiers=[fast, ultra]),
                      dict(ordinary, model='fast-only', serviceTiers=[fast]),
                      dict(ordinary, model='ultrafast-only', serviceTiers=[ultra])]
        reply(q, {'data': models})
    elif m in ('thread/start', 'thread/resume'):
        if m == 'thread/resume':
            thread = p.get('threadId', 'parent-thread')
        else:
            started += 1
            thread = 'parent-thread' if started == 1 else f'parent-thread-{started}'
        # As Codex 0.160.0 does: a resume that names a posture gets it; one
        # that names none keeps the thread's approval policy but, in a new
        # process, takes the configured sandbox (RESUME_SANDBOX names it).
        sandbox = {'danger-full-access': 'dangerFullAccess', 'workspace-write': 'workspaceWrite'}.get(
            p.get('sandbox'), os.environ.get('RESUME_SANDBOX', 'dangerFullAccess') if m == 'thread/resume' else 'dangerFullAccess')
        if folder_tests:
            cwd = p.get('cwd', str(root / 'workspace'))
            environments[thread] = [{'environmentId': 'local', 'cwd': cwd,
                                     'runtimeWorkspaceRoots': p.get('runtimeWorkspaceRoots', [cwd])}]
        reply(q, {'thread': {'id': thread, 'status': {'type': 'idle'}}, 'model': 'fixture',
                  'approvalPolicy': 'never', 'approvalsReviewer': 'user', 'sandbox': {'type': sandbox}})
    elif folder_tests and m == 'thread/settings/update' and 'environments' in p:
        local = p['environments'][0]
        # A stand-in that acknowledges the request but leaves its roots alone.
        if all(Path(path).name != 'ignored' for path in local['runtimeWorkspaceRoots']):
            environments[p['threadId']] = p['environments']
        reply(q, {})
    elif folder_tests and m == 'thread/read' and p['threadId'] in environments:
        reply(q, {'thread': {'id': p['threadId'], 'environments': environments[p['threadId']]}})
    elif m == 'thread/goal/get':
        reply(q, {'goal': None})
    elif m == 'turn/start':
        parent = p.get('threadId', parent)
        child = 'child-thread' if parent == 'parent-thread' else f'{parent}-child'
        reply(q, {'turn': {'id': 'parent-turn', 'status': 'inProgress'}})
        if any(part.get('text') == 'hold' for part in p.get('input', [])):
            # A turn still running, until the client interrupts it.
            notify('turn/started', {'threadId': parent, 'turn': {'id': 'parent-turn', 'status': 'inProgress'}})
            continue
        notify('turn/started', {'threadId': parent, 'turn': {'id': 'parent-turn', 'status': 'inProgress'}})
        if v2:
            activity('spawn-1', 'started')
        else:
            collab('spawn-1', 'spawnAgent', {child: {'status': 'pendingInit', 'message': None}}, False, 'Count the files')
            collab('spawn-1', 'spawnAgent', {child: {'status': 'pendingInit', 'message': None}}, True, 'Count the files')
        # The child's own work, reported to the parent's client.
        notify('thread/status/changed', {'threadId': child, 'status': {'type': 'active', 'activeFlags': []}})
        notify('turn/started', {'threadId': child, 'turn': {'id': 'child-turn', 'status': 'inProgress'}})
        notify('item/reasoning/summaryTextDelta', {'threadId': child, 'turnId': 'child-turn', 'itemId': 'r', 'delta': 'child thinking'})
        notify('item/agentMessage/delta', {'threadId': child, 'turnId': 'child-turn', 'itemId': 'c', 'delta': 'There are 3 files.'})
        notify('item/completed', {'threadId': child, 'turnId': 'child-turn', 'item': {'type': 'agentMessage', 'id': 'c', 'text': 'There are 3 files.'}})
        notify('turn/plan/updated', {'threadId': child, 'turnId': 'child-turn', 'explanation': None,
                                     'plan': [{'step': 'child step', 'status': 'inProgress'}]})
        usage(child, 'child-turn', 900)
        notify('error', {'threadId': child, 'turnId': 'child-turn', 'error': {'message': 'child trouble'}, 'willRetry': False})
        notify('turn/completed', {'threadId': child, 'turn': {'id': 'child-turn', 'status': 'completed'}})
        if v2:
            collab('wait-1', 'wait', {}, False)
            activity('subagent-completed-1', 'completed')
            collab('wait-1', 'wait', {}, True)
        else:
            collab('wait-1', 'wait', {child: {'status': 'completed', 'message': 'There are 3 files.'}}, True)
        notify('item/agentMessage/delta', {'threadId': parent, 'turnId': 'parent-turn', 'itemId': 'p', 'delta': 'The subagent counted 3 files.'})
        usage(parent, 'parent-turn', 100)
        notify('turn/completed', {'threadId': parent, 'turn': {'id': 'parent-turn', 'status': 'completed'}})
    elif 'id' in q:
        reply(q, {})

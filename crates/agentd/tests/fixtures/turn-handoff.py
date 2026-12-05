#!/usr/bin/python3
"""Codex, Claude, Muse, Grok and Antigravity peers whose turns end only when told. Run no model.

A turn ends when the test creates `$HOME/go`, and agentd's notification of that
end is larger than a pipe holds: the end's reason is long, or for Muse, which
caps the reason, the turn's own id.
"""
import json
import os
from pathlib import Path
import sys
import threading
import time
import uuid
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)

root = Path(os.environ['HOME'])
agent = Path(sys.argv[0]).name
args = sys.argv[1:]
reason = 'x' * 256 * 1024
output = threading.Lock()
native = None
# Several Codex conversations may share one app-server, each thread its own id.
started = 0

def send(value):
    with output:
        print(json.dumps(value), flush=True)

def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})

def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})

def when_told(end):
    """End the running turn once the test says so, off the input loop."""
    def wait():
        go = root / 'go'
        while not go.exists():
            time.sleep(0.005)
        go.unlink()
        end()
    threading.Thread(target=wait, daemon=True).start()

if '--version' in args:
    print('1.0.0-fixture')
    sys.exit(0)

if agent == 'claude':
    for line in sys.stdin:
        q = json.loads(line)
        if q.get('type') == 'control_request':
            sub = q['request']['subtype']
            if sub == 'get_memory_dialog':
                data = {'files': [{'kind': 'user', 'path': '/fixture/CLAUDE.md', 'label': 'User instructions', 'description': '', 'exists': True}],
                        'folders': [{'kind': 'auto', 'path': '/fixture/memory/', 'label': 'Open auto-memory folder', 'description': ''}],
                        'memories': [{'name': 'MEMORY.md', 'path': '/fixture/memory/MEMORY.md', 'description': 'Index', 'type': None, 'modified_ms': 1}],
                        'auto_memory': {'enabled': True, 'toggleable': True, 'status': 'on'}}
            elif sub == 'get_context_usage':
                data = {'totalTokens': 100, 'maxTokens': 1000000, 'categories': [],
                        'memoryFiles': [{'path': '/fixture/CLAUDE.md', 'tokens': 23},
                                        {'path': '/fixture/memory/MEMORY.md', 'tokens': 26}]}
            else:
                data = {'models': [{'value': 'default', 'displayName': 'Fixture'}], 'commands': []} if sub in ('initialize', 'list_models') else {}
            send({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': q['request_id'], 'response': data}})
        elif q.get('type') == 'user':
            when_told(lambda: send({'type': 'result', 'subtype': 'success', 'result': 'done', 'is_error': False, 'stop_reason': reason}))
    sys.exit(0)

for line in sys.stdin:
    q = json.loads(line)
    m, p = q.get('method'), q.get('params', {})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'version': '1.3.0'}, 'protocolVersion': 1,
                  'agentCapabilities': {'loadSession': True}, 'authMethods': [], '_meta': {'availableCommands': []}})
    elif m == 'model/list':
        reply(q, {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low',
                            'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}], 'models': [{'modelId': 'fixture'}]})
    elif m == 'thread/start':
        started += 1
        native = 'fixture-thread' if started == 1 else f'fixture-thread-{started}'
        reply(q, {'thread': {'id': native}, 'model': 'fixture', 'approvalPolicy': 'never', 'approvalsReviewer': 'user',
                  'sandbox': {'type': 'dangerFullAccess'}})
    elif m == 'session/start':
        native = 'fixture-session'
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'approvalMode': {'mode': 'allowAll'}}})
    elif m == 'session/new':
        native = 'fixture-grok'
        reply(q, {'sessionId': native, 'models': {'currentModelId': 'fixture',
                                                  'availableModels': [{'modelId': 'fixture', 'name': 'Fixture'}]}})
    elif m == 'turn/start' and agent == 'codex':
        turn = str(uuid.uuid4())
        reply(q, {'turn': {'id': turn}})
        when_told(lambda turn=turn, thread=p.get('threadId', native): notify('turn/completed', {
            'threadId': thread, 'turn': {'id': turn, 'status': 'failed', 'error': {'message': reason}}}))
    elif m == 'turn/start':
        # Synchord keeps the id Muse gives a turn.
        turn = f'{uuid.uuid4()}-{reason[:128 * 1024]}'
        reply(q, {'turnId': turn})
        when_told(lambda turn=turn: notify('turn/completed', {
            'sessionId': native, 'turnId': turn, 'terminal': 'completed'}))
    elif m == 'session/prompt':
        when_told(lambda q=q: reply(q, {'stopReason': reason}))
    elif m == '_x.ai/session/info':
        reply(q, {'context': {'used': 10, 'total': 100, 'freeTokens': 90, 'usagePct': 10}, 'turns': 0})
    elif 'id' in q:
        reply(q, {})

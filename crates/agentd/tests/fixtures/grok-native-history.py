#!/usr/bin/python3
"""A Grok Build 1.0.40 stand-in for its own history: `session/list` lists every
session with its workspace, and `session/load` replays one as session updates
before answering, as the installed CLI did offline on 2026-09-24
(a local measurement). Serves a live conversation too. Runs no model.
"""
import json
import os
from pathlib import Path
import sys

root = Path(os.environ['HOME'])
workspace = str(root / 'grok-work')
SESSION = 'grok-native-1'

if '--version' in sys.argv:
    print('grok 1.0.40 (fixture)')
    sys.exit(0)


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def refuse(q, code, message, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'error': {'code': code, 'message': message, 'data': data}})


# Grok Build 2.0.6 opens a conversation in one process at a time, and refuses
# the next: `one-process` in the home turns that on, and holds the process.
one_process = root / 'one-process'


def update(value):
    send({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'sessionId': SESSION, 'update': value}})


with (root / 'reader-pids').open('a') as pids:
    pids.write(f'{os.getpid()}\n')
for line in sys.stdin:
    q = json.loads(line)
    with (root / 'calls.jsonl').open('a') as log:
        log.write(json.dumps({'pid': os.getpid(), 'method': q.get('method'), 'params': q.get('params')}) + '\n')
    m, p = q.get('method'), q.get('params', {})
    if m == 'initialize':
        reply(q, {'protocolVersion': 1, 'agentCapabilities': {'loadSession': True}, 'authMethods': []})
    elif m == 'session/list':
        sessions = [{'sessionId': SESSION, 'cwd': workspace, 'title': 'Grok history example',
                     'updatedAt': '2026-09-24T05:57:16Z'},
                    {'sessionId': 'grok-native-2', 'cwd': '/nonexistent-grok-dir', 'title': ''}]
        if p.get('cwd'):
            sessions = [s for s in sessions if s['cwd'] == p['cwd']]
        reply(q, {'sessions': sessions})
    elif m == 'session/load' and one_process.exists() and one_process.read_text() not in ('', str(os.getpid())):
        held = one_process.read_text()
        refuse(q, -32600, 'Invalid request', {
            'code': 'held_by_other_process', 'heldBy': 'other_window', 'sourceKind': 'daemon_native',
            'message': f"session '{p.get('sessionId')}' is open in another grok process (pid {held}). "
                       'Switch to that grok to use it, or quit that grok, then try again here.'})
    elif m == 'session/load':
        if one_process.exists():
            one_process.write_text(str(os.getpid()))
        # 2.0.6 has a conversation's lease open while it does, and lets go of
        # it some time after it closes: here, once the process ends.
        leases = root / '.grok' / 'agent-host' / 'session-leases'
        if leases.is_dir():
            lease = (leases / f"{p.get('sessionId')}.lock").open('a')
        if p.get('sessionId') == SESSION:
            update({'sessionUpdate': 'user_message_chunk', 'content': {'type': 'text', 'text': 'Explain the parser'},
                    '_meta': {'promptIndex': 0}})
            update({'sessionUpdate': 'tool_call', 'toolCallId': 'call_1', 'title': 'read_file', 'kind': 'read',
                    'status': 'completed'})
            update({'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': 'Original Grok answer'}})
            update({'sessionUpdate': 'user_message_chunk', 'content': {'type': 'text', 'text': 'And the lexer?'},
                    '_meta': {'promptIndex': 1}})
            update({'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': 'Second Grok answer'}})
            update({'sessionUpdate': 'available_commands_update', 'availableCommands': []})
        reply(q, {'sessionId': p.get('sessionId'), 'models': {'currentModelId': 'grok-4.6',
                  'availableModels': [{'modelId': 'grok-4.6', 'name': 'Grok 4.6'}]}})
    elif m == 'session/new':
        reply(q, {'sessionId': 'grok-new', 'models': {'currentModelId': 'grok-4.6',
                  'availableModels': [{'modelId': 'grok-4.6', 'name': 'Grok 4.6'}]}})
    elif m == 'session/prompt':
        # A restored conversation without saved permissions now asks. This
        # local command configures the holder; it is never a model prompt.
        assert p['prompt'] == [{'type': 'text', 'text': '/always-approve off'}]
        reply(q, {'stopReason': 'end_turn', '_meta': {'totalTokens': 0}})
    elif m == 'session/close':
        if one_process.exists() and one_process.read_text() == str(os.getpid()):
            one_process.write_text('')
        reply(q, {'_meta': {'x.ai/closeOutcome': 'closed'}})
    elif m == '_x.ai/session/delete':
        # 1.0.46 answers {success: true} for a real id, an unknown id, and a
        # second delete. success false is the refusal the adapter surfaces.
        if p.get('sessionId') == 'refuse-delete':
            reply(q, {'success': False})
        else:
            reply(q, {'success': True})
    elif m == '_x.ai/session/search' and (root / 'search-fails').exists():
        refuse(q, -32603, 'search is not available', None)
    elif m == '_x.ai/session/search':
        # 2.0.6 searches its own conversations. While it makes its index, it
        # says so and has nothing yet.
        asked = root / 'searched'
        making = not asked.exists()
        asked.write_text(p['query'])
        found = [{'sessionId': SESSION, 'cwd': workspace, 'summary': 'Grok history example',
                  'updatedAt': '2026-12-02T00:00:00Z', 'score': 1.0, 'matchedFields': ['content'],
                  'source': 'agent-host'}]
        reply(q, {'result': {'results': [] if making else found, 'nextOffset': None, 'bootstrapping': making}})
    elif m == '_x.ai/commands/list':
        reply(q, {'availableCommands': []})
    elif 'id' in q:
        reply(q, {})

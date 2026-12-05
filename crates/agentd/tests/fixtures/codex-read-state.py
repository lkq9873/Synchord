#!/usr/bin/python3
"""Synthetic Codex durable read state, as measured on 0.163.0. No account/model."""
import json
import os
from pathlib import Path
import sys

if '--version' in sys.argv:
    print('codex-cli 0.163.0')
    sys.exit(0)

root = Path(os.environ['HOME'])
case = os.environ.get('READ_STATE_CASE', '')
threads = []
# The thread's receipt: unread at its finished turn until it is marked.
state = {'firstUnread': {'type': 'turn', 'turnId': 'turn-0'}, 'revision': 'revision-1'}


def reply(q, result):
    print(json.dumps({'id': q['id'], 'result': result}), flush=True)


for line in sys.stdin:
    q = json.loads(line)
    with (root / 'calls.jsonl').open('a') as log:
        log.write(json.dumps(q) + '\n')
    if 'id' not in q or 'method' not in q:
        continue
    method = q['method']
    p = q.get('params', {})
    if method == 'initialize':
        reply(q, {})
    elif method == 'model/list':
        reply(q, {'data': [{'model': 'fixture', 'displayName': 'Fixture',
                           'defaultReasoningEffort': 'low', 'isDefault': True,
                           'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]})
    elif method == 'thread/start':
        tid = 'thread-' + str(len(threads))
        threads.append(tid)
        reply(q, {'thread': {'id': tid}})
    elif method == 'thread/read':
        result = {'thread': {'id': p['threadId']}}
        # An older Codex sends no receipt; an ineligible thread sends null.
        if case == 'unavailable':
            result['readState'] = None
        elif case != 'older':
            result['readState'] = state
        reply(q, result)
    elif method == 'thread/readState/update':
        # A reader of its own started none: the thread is any this home has.
        assert p['threadId'].startswith('thread-') and p['operation'] == {'type': 'read'}
        if case == 'conflict' or p['expectedRevision'] != state['revision']:
            # Codex moved on (a mark from Codex Desktop, a new result).
            state = {'firstUnread': {'type': 'threadStart'}, 'revision': 'revision-9'}
            print(json.dumps({'id': q['id'], 'error': {
                'code': -32600, 'message': 'thread read state changed',
                'data': {'reason': 'readStateConflict', 'readState': state}}}), flush=True)
            continue
        state = {'firstUnread': None, 'revision': 'revision-2'}
        reply(q, {'readState': state})
    elif method == 'thread/goal/get':
        reply(q, {'goal': None})
    elif method == 'thread/backgroundTerminals/list':
        reply(q, {'data': []})
    elif method == 'thread/unsubscribe':
        reply(q, {'status': 'unsubscribed'})
    else:
        reply(q, {})

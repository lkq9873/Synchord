#!/usr/bin/python3
"""Codex 0.157.1 parent/descendant reads, with synthetic identities and history."""
import json
import os
from pathlib import Path
import sys

if '--version' in sys.argv:
    print('codex-cli 0.157.1')
    sys.exit(0)

root = Path(os.environ['HOME'])
case = os.environ.get('SUBAGENTS_CASE', '')
threads = {}
families = {}
running = {}


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, value):
    send({'id': q['id'], 'result': value})


def error(q):
    send({'id': q['id'], 'error': {'code': -32600, 'message': 'Synthetic history unavailable'}})


def child(tid, parent, path=None, status='idle'):
    return {'id': tid, 'parentThreadId': parent, 'name': None,
            'model': 'child-model-' + tid, 'reasoningEffort': 'high' if path else None,
            'agentNickname': 'Nickname ' + tid,
            'createdAt': 100, 'updatedAt': 200,
            'status': {'type': status, 'activeFlags': ['waitingOnApproval']},
            'path': '/PRIVATE-ROLLOUT-PATH', 'cwd': '/PRIVATE-WORKSPACE',
            'preview': 'FIRST-PROMPT-NOT-LAST-MESSAGE', 'extra': {'secret': 'PRIVATE'},
            'source': {'subAgent': {'thread_spawn': {
                'parent_thread_id': parent, 'agent_path': path, 'depth': 1}}}}


def message(tid, index):
    return {'turnId': 'turn-' + tid, 'item': {
        'id': 'message-' + str(index), 'type': 'agentMessage',
        'text': ('新' * 3000) if case == 'bounded' else tid + ' reply ' + str(index),
        'private': 'PRIVATE-NATIVE-PAYLOAD'}, 'startedAtMs': 201000, 'completedAtMs': 202000}


for line in sys.stdin:
    q = json.loads(line)
    with (root / 'calls.jsonl').open('a') as log:
        log.write(json.dumps(q) + '\n')
    if 'id' not in q or 'method' not in q:
        continue
    method = q['method']
    p = q.get('params', {})
    tid = p.get('threadId')
    if method == 'initialize':
        reply(q, {})
    elif method == 'model/list':
        reply(q, {'data': [{'model': 'fixture', 'displayName': 'Fixture',
                           'defaultReasoningEffort': 'low', 'isDefault': True,
                           'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]})
    elif method == 'thread/start':
        tid = 'root-' + str(len(families))
        threads[tid] = {'id': tid, 'parentThreadId': None, 'source': 'appServer'}
        if case == 'bounded':
            children = [child(tid + '-' + str(i), tid) for i in range(50)]
        elif case == 'empty':
            children = []
        else:
            children = [child(tid + '-v1', tid),
                        child(tid + '-v2', tid, '/root/counter', 'active'),
                        child(tid + '-grand', tid + '-v2', '/root/counter/nested', 'notLoaded')]
        families[tid] = children
        threads.update({c['id']: c for c in children})
        threads.update({'foreign': child('foreign', 'foreign-root', '/root/counter'),
                        'foreign-root': {'id': 'foreign-root', 'parentThreadId': None},
                        'side': {'id': 'side', 'parentThreadId': None, 'forkedFromId': tid},
                        'cycle-a': child('cycle-a', 'cycle-b'), 'cycle-b': child('cycle-b', 'cycle-a'),
                        'wrong-id': child('different-id', tid)})
        reply(q, {'thread': threads[tid]})
    elif method == 'thread/list':
        assert p['useStateDbOnly'] is True and p['sourceKinds'] == ['subAgentThreadSpawn']
        assert p['modelProviders'] == [] and p['archived'] is False and p['limit'] == 50
        assert 'parentThreadId' not in p and 'cursor' not in p
        rows = families[p['ancestorThreadId']]
        if case == 'activity':
            send({'method': 'item/started', 'params': {
                'threadId': p['ancestorThreadId'], 'turnId': 'past-parent-turn',
                'item': {'id': 'late-activity', 'type': 'subAgentActivity',
                         'kind': 'started', 'agentThreadId': rows[1]['id'],
                         'agentPath': '/root/counter', 'model': 'activity-child-model',
                         'reasoningEffort': 'low'}}})
        if case == 'failure':
            error(q)
        elif case == 'malformed':
            reply(q, {})
        elif case == 'foreign-list':
            reply(q, {'data': [threads['foreign']]})
        elif case == 'duplicate':
            reply(q, {'data': rows + rows})
        elif case == 'oversized':
            reply(q, {'data': [rows[0]] * 51})
        else:
            reply(q, {'data': rows, 'nextCursor': 'more' if case == 'bounded' else None})
    elif method == 'thread/read':
        assert p['includeTurns'] is False
        if tid not in threads:
            error(q)
        else:
            reply(q, {'thread': threads[tid]})
    elif method == 'thread/items/list':
        assert p['sortDirection'] == 'desc' and p['limit'] in [20, 100] and 'cursor' not in p
        if case == 'preview-failure' and tid.endswith('-v2'):
            error(q)
        elif case == 'bounded':
            reply(q, {'data': [message(tid, i) for i in range(p['limit'])], 'nextCursor': 'older'})
        elif case == 'empty-history':
            reply(q, {'data': []})
        elif case == 'malformed-history':
            reply(q, {'data': [{'turnId': 'turn', 'item': {'type': 'agentMessage'}}]})
        else:
            reply(q, {'data': [
                {'turnId': 'turn-' + tid, 'item': {'id': 'tool', 'type': 'commandExecution',
                 'command': 'echo fixture', 'aggregatedOutput': 'ok', 'status': 'completed'}},
                message(tid, 1),
                {'turnId': 'turn-' + tid, 'item': {'id': 'prompt', 'type': 'userMessage',
                 'content': [{'type': 'text', 'text': 'Synthetic task'}]}}
            ], 'nextCursor': None})
    elif method == 'turn/start':
        if p['input'][0]['text'] == 'crash':
            sys.exit(7)
        running[tid] = 'turn-active'
        send({'method': 'turn/started', 'params': {'threadId': tid, 'turn': {'id': 'turn-active', 'status': 'inProgress'}}})
        reply(q, {'turn': {'id': 'turn-active'}})
    elif method == 'turn/interrupt':
        reply(q, {})
        send({'method': 'turn/completed', 'params': {'threadId': tid, 'turn': {'id': running.pop(tid), 'status': 'interrupted'}}})
    elif method == 'thread/backgroundTerminals/list':
        reply(q, {'data': []})
    elif method == 'thread/backgroundTerminals/clean':
        reply(q, {})
    elif method == 'thread/goal/get':
        reply(q, {'goal': None})
    elif method == 'thread/unsubscribe':
        reply(q, {'status': 'unsubscribed'})
    else:
        # Any accidental write/resume must fail even if the test did not inspect it.
        if method.startswith(('thread/', 'turn/', 'config/')):
            raise AssertionError('Unexpected mutation: ' + method)
        reply(q, {})

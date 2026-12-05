#!/usr/bin/python3
"""Synthetic Codex memory controls measured on 0.155.1/0.157.1. No account/model."""
import json
import os
from pathlib import Path
import sys

if '--version' in sys.argv:
    print('codex-cli 0.157.1')
    sys.exit(0)

root = Path(os.environ['HOME'])
case = os.environ.get('MEMORIES_CASE', '')
config = {'features': {'memories': False}, 'memories': None,
          'unrelated': 'PRIVATE-CONFIG-MUST-NOT-LEAVE-ADAPTER'}
threads = []
writes = 0
mode_attempts = 0
running = {}


def reply(q, result):
    print(json.dumps({'id': q['id'], 'result': result}), flush=True)


def error(q, message):
    print(json.dumps({'id': q['id'], 'error': {'code': -32601, 'message': message}}), flush=True)


def note(method, tid, **params):
    print(json.dumps({'method': method, 'params': {'threadId': tid, **params}}), flush=True)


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
        tid = 'thread-' + str(len(threads))
        threads.append(tid)
        reply(q, {'thread': {'id': tid}})
    elif method == 'thread/memory/read':
        assert p == {'threadId': tid} and tid in threads
        if case == 'summary-unsupported':
            error(q, 'unknown method')
        elif case == 'summary-failure':
            print(json.dumps({'id': q['id'], 'error': {'code': -32000, 'message': 'summary read refused'}}), flush=True)
        elif case == 'summary-malformed':
            reply(q, {'summary': 42})
        elif case == 'summary-missing':
            reply(q, {})
        else:
            reply(q, {'summary': 'SYNTHETIC SELECTED MEMORY' if case == 'summary' else None})
    elif method == 'thread/resume':
        threads.append(tid)
        reply(q, {'thread': {'id': tid}})
    elif method == 'config/read':
        if case == 'unsupported' or (case == 'readback-failure' and writes):
            error(q, 'memory configuration unavailable')
        elif case == 'malformed':
            reply(q, {'config': {'memories': {'use_memories': 'unknown'}}})
        else:
            reply(q, {'config': config, 'origins': {}})
    elif method == 'config/batchWrite':
        assert p['reloadUserConfig'] is True
        assert not p.get('filePath') and not p.get('expectedVersion')
        if case == 'write-failure':
            error(q, 'user config is read only')
            continue
        writes += 1
        for edit in p['edits']:
            key = edit['keyPath']
            assert key in ['features.memories', 'features.memory_tool',
                           'memories.use_memories', 'memories.generate_memories']
            assert isinstance(edit['value'], bool) and edit['mergeStrategy'] == 'replace'
            section, key = key.split('.')
            if config.get(section) is None:
                config[section] = {}
            config[section][key] = edit['value']
        if case == 'override':
            config['memories'] = {'use_memories': True, 'generate_memories': True}
            config['features']['memories'] = False
        reply(q, {'status': 'okOverridden' if case == 'override' else 'ok',
                  'version': 'synthetic-version', 'filePath': str(root / 'config.toml')})
    elif method == 'thread/memoryMode/set':
        assert tid in threads and p['mode'] in ['enabled', 'disabled']
        mode_attempts += 1
        if case == 'mode-failure' and mode_attempts == 1:
            error(q, 'thread memory mode unavailable')
        else:
            reply(q, {})
    elif method == 'memory/reset':
        assert p == {}
        if case == 'reset-failure':
            error(q, 'memory reset unavailable')
        else:
            reply(q, {})
    elif method == 'turn/start':
        assert tid in threads
        turn = 'turn-' + str(len(running))
        running[tid] = turn
        note('turn/started', tid, turn={'id': turn, 'status': 'inProgress'})
        reply(q, {'turn': {'id': turn}})
    elif method == 'turn/interrupt':
        reply(q, {})
        note('turn/completed', tid, turn={'id': running.pop(tid), 'status': 'interrupted'})
    elif method == 'thread/backgroundTerminals/list':
        reply(q, {'data': []})
    elif method == 'thread/goal/get':
        reply(q, {'goal': None})
    elif method == 'thread/unsubscribe':
        reply(q, {'status': 'unsubscribed'})
    else:
        reply(q, {})

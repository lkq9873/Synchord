#!/usr/bin/python3
"""Five isolated native peers. Log wire input without executing any skill/model."""
import json
import os
from pathlib import Path
import sys
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)

root = Path(os.environ['HOME'])
agent = Path(sys.argv[0]).name
args = sys.argv[1:]
native = 'fixture-native'
turn = None
hold = os.environ.get('HOLD_TURN') == '1'

def send(value):
    print(json.dumps(value), flush=True)

def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})

def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})

def complete():
    if agent == 'codex':
        notify('turn/completed', {'threadId': native, 'turn': {'id': turn, 'status': 'completed'}})
    elif agent == 'muse':
        notify('turn/completed', {'sessionId': native, 'turnId': turn, 'terminal': 'completed'})

def skills():
    if (root / 'removed').exists():
        return []
    return [{'name': 'example-skill', 'selector': 'plugin:example-skill',
             'displayName': 'Example', 'description': 'Fixture skill', 'source': 'plugin',
             'path': str(root / 'SKILL.md'), 'enabled': True, 'argumentHint': '<subject>',
             '_meta': {'scope': 'project', 'path': str(root / 'SKILL.md')}}]

if '--version' in args:
    print('2.1.280-fixture')
    sys.exit(0)
for line in sys.stdin:
    q = json.loads(line)
    with (root / 'calls.jsonl').open('a') as log:
        log.write(json.dumps({'agent': agent, 'request': q}) + '\n')
    if agent == 'claude':
        if q.get('type') == 'control_request':
            sub = q['request']['subtype']
            data = {'models': [{'value': 'default', 'displayName': 'Fixture'}], 'commands': skills()} if sub in ('initialize', 'list_models') else {}
            send({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': q['request_id'], 'response': data}})
        elif q.get('type') == 'user':
            send({'type': 'result', 'subtype': 'success', 'result': 'done', 'is_error': False, 'stop_reason': 'completed'})
        continue
    m, p = q.get('method'), q.get('params', {})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'version': '1.3.0'}, 'protocolVersion': 1,
                  'agentCapabilities': {'loadSession': True}, 'authMethods': [], '_meta': {'availableCommands': skills()}})
    elif m == 'model/list':
        reply(q, {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low', 'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}], 'models': [{'modelId': 'fixture'}]})
    elif m in ('thread/start', 'thread/resume'):
        reply(q, {'thread': {'id': native}, 'model': 'fixture', 'approvalPolicy': 'never', 'sandbox': {'type': 'dangerFullAccess'}})
    elif m in ('session/start', 'session/resume'):
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'approvalMode': {'mode': 'allowAll'}}})
    elif m in ('session/new', 'session/load'):
        reply(q, {'sessionId': native, 'models': {'currentModelId': 'fixture', 'availableModels': [{'modelId': 'fixture', 'name': 'Fixture'}]}})
    elif m == 'skills/list':
        reply(q, {'data': [{'cwd': p['cwds'][0], 'skills': skills(), 'errors': []}]})
    elif m == 'skill/list':
        reply(q, {'skills': skills()})
    elif m == '_x.ai/commands/list':
        reply(q, {'commands': skills()})
    elif m == 'turn/start':
        turn = p.get('commandId', 'fixture-turn')
        reply(q, {'turn': {'id': turn}, 'turnId': turn})
        if not hold:
            complete()
    elif m == 'session/prompt':
        reply(q, {'stopReason': 'end_turn'})
    elif m in ('turn/cancel', 'turn/interrupt'):
        reply(q, {})
        complete()
    elif 'id' in q:
        reply(q, {})

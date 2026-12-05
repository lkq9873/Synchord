#!/usr/bin/python3
"""Models 0.164.0 accepting turn/start before its interrupt slot is ready.

The rejected interrupt names stay fixed; the other active slot in an error
must never become the client's cancel target. No account, network or model.
"""
import json
import os
import sys
import threading

if '--version' in sys.argv:
    print('0.164.0-fixture')
    sys.exit(0)

lock = threading.RLock()
threads = {}


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def reply(q, value):
    send({'id': q['id'], 'result': value})


def notify(method, thread, turn, status):
    send({'method': method, 'params': {
        'threadId': thread, 'turn': {'id': turn, 'status': status}}})


def accepted(q, thread, turn):
    reply(q, {'turn': {'id': turn, 'status': 'inProgress'}})
    notify('turn/started', thread, turn, 'inProgress')


for line in sys.stdin:
    q = json.loads(line)
    method, p = q.get('method'), q.get('params', {})
    if not method:
        continue
    if method == 'initialize':
        reply(q, {'userAgent': 'early-stop fixture'})
    elif method == 'model/list':
        reply(q, {'data': [{'model': 'fixture', 'displayName': 'Fixture',
                           'defaultReasoningEffort': 'low',
                           'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]})
    elif method == 'thread/start':
        thread = f'thread-{len(threads) + 1}'
        threads[thread] = {'seq': 0}
        reply(q, {'thread': {'id': thread}, 'model': 'fixture',
                  'approvalPolicy': 'never', 'sandbox': {'type': 'dangerFullAccess'}})
    elif method == 'thread/goal/get':
        reply(q, {'goal': None})
    elif method == 'turn/start':
        thread = p['threadId']
        state = threads[thread]
        state['seq'] += 1
        turn = f'{thread}-turn-{state["seq"]}'
        text = p['input'][0]['text']
        state.update(turn=turn, attempts=0, text=text)
        if text == 'delay response':
            timer = threading.Timer(0.3, accepted, args=(q, thread, turn))
            timer.daemon = True
            timer.start()
        else:
            accepted(q, thread, turn)
        if text == 'complete':
            notify('turn/completed', thread, turn, 'completed')
            state['turn'] = None
    elif method == 'turn/interrupt':
        with open(os.path.join(os.environ['HOME'], 'interrupts.jsonl'), 'a') as log:
            log.write(json.dumps(p) + '\n')
        thread = p['threadId']
        state = threads[thread]
        state['attempts'] += 1
        error = None
        if state['text'] == 'refuse':
            error = 'permission denied by fixture'
        elif state['text'] in ('early', 'delay response'):
            if state['attempts'] == 1:
                error = 'no active turn to interrupt'
            elif state['attempts'] == 2:
                error = f'expected active turn id {p["turnId"]} but found older-native-turn'
        if error:
            send({'id': q['id'], 'error': {'code': -32600, 'message': error}})
            if state['text'] == 'refuse':
                timer = threading.Timer(0.2, notify, args=(
                    'turn/completed', thread, state['turn'], 'completed'))
                timer.daemon = True
                timer.start()
        elif p['turnId'] != state['turn']:
            send({'id': q['id'], 'error': {'code': -32600, 'message': 'wrong target'}})
        else:
            reply(q, {})
            notify('turn/completed', thread, state['turn'], 'interrupted')
            state['turn'] = None
    elif 'id' in q:
        reply(q, {})

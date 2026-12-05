#!/usr/bin/python3
"""A `muse serve` stand-in for background tasks, as Muse Code 1.3.0 behaved on
2026-09-26 with `muse-spark-1.2` at `minimal` effort. Runs no model.

A prompt naming "slow" runs `bash` that stays running; "quick" runs one that
ends where it ran. `task/background` flips the running item with
`item/updated` (`background: true`) before its ack; the turn then answers and
ends while the command runs on. The command's `item/completed` comes later,
under the turn that started it, and Muse then begins a turn of its own about
it. `task/stop` ends a background command as `cancelled`, likewise followed by
a turn Muse begins; it is accepted for a finished task too. `task/stopAll`
stops every background command.

FINISH_AFTER_MS: when a background command finishes on its own (default 300).
HOLD_TASK=1: a background command runs until it is stopped.
"""
import json
import os
from pathlib import Path
import sys
import threading
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)

root = Path(os.environ['HOME'])
args = sys.argv[1:]
finish_after = int(os.environ.get('FINISH_AFTER_MS', '300')) / 1000
hold = os.environ.get('HOLD_TASK') == '1'
native = 'muse-tasks-session'
out = threading.Lock()
state = {'turn': None, 'task': None, 'turn_of_task': None, 'begun': 0, 'background': set()}
ARGS = json.dumps({'command': 'sleep 25; echo finished-one', 'description': 'Run requested sleep command',
                   'yield_time_ms': 1000})

if '--version' in args:
    print('1.3.0')
    sys.exit(0)


def send(value):
    with out:
        print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


def record(entry):
    with open(root / 'calls.jsonl', 'a') as calls:
        calls.write(json.dumps(entry) + '\n')


def tool(task, turn, revision, status, **fields):
    item = dict(fields, itemId=task, kind='toolCall', tool='bash', args=ARGS, turnId=turn,
                revision=revision, status=status)
    method = 'item/started' if revision == 1 else ('item/updated' if status == 'inProgress' else 'item/completed')
    notify(method, {'item': item})


def message(turn, text):
    state['begun'] += 1
    notify('item/completed', {'item': {'itemId': f'message-{state["begun"]}', 'kind': 'agentMessage',
                                       'turnId': turn, 'status': 'completed', 'revision': 1, 'text': text}})


def end_turn(turn, terminal='completed'):
    state['turn'] = None
    notify('turn/completed', {'turnId': turn, 'terminal': terminal})


def muse_turn(text):
    """A turn Muse begins about a task's end."""
    state['begun'] += 1
    turn = f'muse-turn-{state["begun"]}'
    state['turn'] = turn
    notify('turn/started', {'turnId': turn, 'commandId': turn})
    message(turn, text)
    end_turn(turn)


def finish(task, status, **fields):
    if task not in state['background']:
        return
    state['background'].discard(task)
    tool(task, state['turn_of_task'], 3, status, background=True, backgroundInitiator='user', **fields)
    muse_turn('finished-one (exit 0)' if status == 'completed' else 'Command cancelled before completion.')


for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    record({'request': q})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.3.0'}})
    elif m == 'initialized':
        pass
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'turn/start':
        turn = p['commandId']
        text = p['input'][0]['text']
        state['turn'] = turn
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn,
                  'disposition': 'started', 'startedNewTurn': True})
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        task = f'task-{turn[-6:]}'
        if 'plan' in text:
            # Muse's to-do list, whole each time (1.4.0 `session/todoListChanged`),
            # and once more after the turn has ended.
            todo = [{'text': 'Read the parser', 'status': 'inProgress', 'activeForm': 'Reading the parser'},
                    {'text': 'Rewrite it in Go', 'status': 'cancelled'}]
            notify('session/todoListChanged', {'items': todo, 'revision': 1, 'sourceTool': 'todo_write',
                                               'sourceRange': {}, 'viewCursor': 'v:1'})
            message(turn, 'Planned.')
            end_turn(turn)
            todo[0]['status'] = 'completed'
            notify('session/todoListChanged', {'items': todo, 'revision': 2, 'sourceTool': 'todo_write',
                                               'sourceRange': {}, 'viewCursor': 'v:2'})
            continue
        if 'slow' in text:
            state['task'], state['turn_of_task'] = task, turn
            tool(task, turn, 1, 'inProgress')
        else:
            tool(task, turn, 1, 'inProgress')
            tool(task, turn, 2, 'completed', visibleOutput='done\n')
            message(turn, 'Done.')
            end_turn(turn)
    elif m == 'task/background':
        task, turn = p['taskId'], state['turn']
        if task != state['task'] or turn is None:
            send({'jsonrpc': '2.0', 'id': q['id'], 'error': {'code': -32011, 'message': 'task not found',
                                                           'data': {'kind': 'notFound'}}})
            continue
        tool(task, turn, 2, 'inProgress', background=True, backgroundInitiator='user')
        state['background'].add(task)
        reply(q, {'commandId': p['commandId'], 'status': 'accepted', 'taskId': task})
        message(turn, 'STARTED')
        end_turn(turn)
        notify('item/delta', {'itemId': task, 'field': 'output', 'delta': 'working\n'})
        if not hold:
            threading.Timer(finish_after, finish, args=(task, 'completed'),
                            kwargs={'visibleOutput': 'finished-one\n'}).start()
    elif m == 'task/stopAll':
        reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        for task in list(state['background']):
            finish(task, 'cancelled', failureReason='cancelled by runtime client')
    elif m == 'task/stop':
        # Accepted whether or not the task still runs, as Muse does.
        reply(q, {'commandId': p['commandId'], 'status': 'accepted', 'taskId': p['taskId']})
        finish(p['taskId'], 'cancelled', failureReason='cancelled by runtime client')
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

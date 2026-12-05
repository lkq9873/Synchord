#!/usr/bin/python3
"""A Codex app-server stand-in for thread goals, as installed Codex 0.155.1
behaved offline on 2026-09-24 (a local measurement). Runs no
model.

A goal set while nothing runs starts a turn Codex begins itself; every step
ends with thread/goal/updated and, while the goal stays active, the next step
follows at once. A message sent during a step joins it. An interrupted step
leaves the goal active without continuing; a later user turn, or resuming the
goal, continues it. A thread opened with an active goal continues at once.

GOAL_STEPS: steps until the model reports the goal complete (default 2).
HOLD_GOAL_TURN=1: a step Codex begins stays running until interrupted.
ACTIVE_GOAL=1: the thread already has an active goal when it is opened.
INITIAL_MODE=plan: native history starts in Plan, which defers goal steps
until Default is explicitly restored (0.164.0 and 0.169.0, both platforms).
"""
import json
import os
from pathlib import Path
import sys

root = Path(os.environ['HOME'])
args = sys.argv[1:]
steps = int(os.environ.get('GOAL_STEPS', '2'))
hold = os.environ.get('HOLD_GOAL_TURN') == '1'
native = 'goal-thread'
goal = None
running = None
turns = []        # {'id', 'auto', 'items'}
steps_done = 0
native_mode = os.environ.get('INITIAL_MODE', 'default')

if '--version' in args:
    print('0.155.1-fixture')
    sys.exit(0)


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def fail(q, code, message):
    send({'jsonrpc': '2.0', 'id': q['id'], 'error': {'code': code, 'message': message}})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})


def goal_view():
    return dict(goal, threadId=native) if goal else None


def goal_updated(turn_id):
    notify('thread/goal/updated', {'threadId': native, 'turnId': turn_id, 'goal': goal_view()})


def find(turn_id):
    return next(turn for turn in turns if turn['id'] == turn_id)


def begin(turn_id, auto):
    global running
    turns.append({'id': turn_id, 'auto': auto, 'items': []})
    running = turn_id
    notify('turn/started', {'threadId': native, 'turn': {'id': turn_id, 'status': 'inProgress'}})


def finish(turn_id, status):
    """End a step; an interrupted one leaves an active goal waiting."""
    global running, steps_done
    if status == 'completed':
        text = f'worked on it ({turn_id})'
        find(turn_id)['items'].append({'type': 'agentMessage', 'id': f'msg-{turn_id}', 'text': text})
        notify('item/agentMessage/delta', {'threadId': native, 'turnId': turn_id, 'itemId': f'msg-{turn_id}', 'delta': text})
    if goal:
        if status == 'completed':
            goal['tokensUsed'] += 2
            if goal['status'] == 'active' and find(turn_id)['auto']:
                steps_done += 1
                if steps_done >= steps:
                    goal['status'] = 'complete'
        goal_updated(turn_id)
    running = None
    notify('turn/completed', {'threadId': native, 'turn': {'id': turn_id, 'status': status}})
    if status == 'completed':
        proceed()


def proceed():
    """Codex's next step toward an active goal, begun on its own."""
    if goal and goal['status'] == 'active' and running is None and native_mode != 'plan':
        turn_id = f'goal-step-{sum(1 for turn in turns if turn["auto"]) + 1}'
        begin(turn_id, True)
        if not hold:
            finish(turn_id, 'completed')


def user_message(q, text):
    return {'type': 'userMessage', 'id': f'user-{q["id"]}',
            **({'clientId': q['params']['clientUserMessageId']} if q['params'].get('clientUserMessageId') else {}),
            'content': [{'type': 'text', 'text': text}]}


def log(entry):
    with (root / 'calls.jsonl').open('a') as out:
        out.write(json.dumps(entry) + '\n')


log({'pid': os.getpid(), 'argv': args})
for line in sys.stdin:
    q = json.loads(line)
    log({'request': q})
    m, p = q.get('method'), q.get('params', {})
    if m == 'initialize':
        reply(q, {'userAgent': 'fixture'})
    elif m == 'model/list':
        reply(q, {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low',
                            'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]})
    elif m in ('thread/start', 'thread/resume'):
        reply(q, {'thread': {'id': native, 'status': {'type': 'idle'}}, 'model': 'fixture',
                  'approvalPolicy': 'never', 'approvalsReviewer': 'user', 'sandbox': {'type': 'dangerFullAccess'}})
        if os.environ.get('ACTIVE_GOAL') == '1' and goal is None:
            goal = {'objective': 'Carried goal', 'status': 'active', 'tokenBudget': None,
                    'tokensUsed': 0, 'timeUsedSeconds': 0, 'createdAt': 1, 'updatedAt': 1}
            goal_updated(None)
            proceed()
    elif m == 'thread/settings/update':
        if (root / 'fail-settings').exists():
            fail(q, -32000, 'settings update refused')
        elif (root / 'old-settings').exists():
            fail(q, -32601, 'method not found')
        else:
            native_mode = p.get('collaborationMode', {}).get('mode', native_mode)
            reply(q, {})
    elif m == 'review/start':
        turn_id = 'review-turn'
        reply(q, {'turn': {'id': turn_id, 'status': 'inProgress'}})
        begin(turn_id, False)
        finish(turn_id, 'completed')
    elif m == 'thread/goal/get':
        reply(q, {'goal': goal_view()})
    elif m == 'thread/goal/set':
        objective, status = p.get('objective'), p.get('status')
        if objective is not None and not objective.strip():
            fail(q, -32600, 'goal objective must not be empty')
            continue
        if objective is not None and len(objective) > 4000:
            fail(q, -32600, 'goal objective must be at most 4000 characters')
            continue
        if objective is None and goal is None:
            fail(q, -32600, 'no goal exists')
            continue
        if objective is not None:
            if goal:
                goal['objective'] = objective
            else:
                goal = {'objective': objective, 'status': 'active', 'tokenBudget': None,
                        'tokensUsed': 0, 'timeUsedSeconds': 0, 'createdAt': 1, 'updatedAt': 1}
                steps_done = 0
        if status:
            goal['status'] = status
        reply(q, {'goal': goal_view()})
        goal_updated(None)
        proceed()
    elif m == 'thread/goal/clear':
        cleared = goal is not None
        goal = None
        reply(q, {'cleared': cleared})
        if cleared:
            notify('thread/goal/cleared', {'threadId': native})
    elif m == 'turn/start':
        native_mode = p.get('collaborationMode', {}).get('mode', native_mode)
        text = next((part.get('text', '') for part in p.get('input', []) if part.get('type') == 'text'), '')
        if running:
            # A message sent during a step joins it.
            find(running)['items'].append(user_message(q, text))
            reply(q, {'turn': {'id': running, 'status': 'inProgress'}})
            continue
        turn_id = f'user-turn-{sum(1 for turn in turns if not turn["auto"]) + 1}'
        reply(q, {'turn': {'id': turn_id, 'status': 'inProgress'}})
        begin(turn_id, False)
        find(turn_id)['items'].append(user_message(q, text))
        finish(turn_id, 'completed')
    elif m == 'turn/steer':
        if running is None or p.get('expectedTurnId') != running:
            fail(q, -32600, 'no active turn to steer')
            continue
        text = next((part.get('text', '') for part in p.get('input', []) if part.get('type') == 'text'), '')
        find(running)['items'].append(user_message(q, text))
        reply(q, {'turnId': running})
    elif m == 'turn/interrupt':
        reply(q, {})
        if running:
            finish(running, 'interrupted')
    elif m == 'thread/turns/list':
        reply(q, {'data': [{'id': turn['id'], 'status': 'completed', 'items': turn['items']}
                           for turn in reversed(turns)], 'nextCursor': None})
    elif m == 'thread/fork':
        reply(q, {'thread': {'id': 'forked-thread', 'forkedFromId': native}})
    elif 'id' in q:
        reply(q, {})

#!/usr/bin/python3
"""A `muse serve` stand-in for session goals, as Muse Code 1.3.0 behaved on
2026-09-26 with `muse-spark-1.2` at `minimal` effort. Runs no model.

`goal/set` on an idle session begins a step at once: `session/goalChanged`,
then `turn/started`, then the ack, which repeats the step's id. While the goal
stays active, every turn's end is followed at once by the next step. The last
step finishes the goal with the `update_goal` tool. Stopping a step pauses the
goal; `goal/resume` continues a paused goal, or an active one left idle. A verb
with no goal is refused `missing_goal`, one the goal's state forbids
`invalid_goal_state`. The goal is kept in $HOME/muse-goal.json, and
`session/resume` with `history: snapshot` serves it in the folded state.

GOAL_STEPS: steps until the model reports the goal complete (default 2).
HOLD_GOAL_TURN=1: a step Muse begins stays running until it is cancelled.
UNSEEN_STEP=1: the first step's `turn/started` is sent only after the next
  `turn/start`, as a session that had not read it yet would see it.
NOTICES=1: once the session starts, the warnings Muse Code 1.4.2's schema
  documents arrive before any turn: a sign-in that cannot serve the model, a
  hole in the view's delivery, and changed skills.

`goal/edit` (1.4) replaces the objective, refused `missing_goal` with no goal;
on an idle active goal it begins a step, as `goal/set` does.
"""
import json
import os
from pathlib import Path
import sys
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)

root = Path(os.environ['HOME'])
args = sys.argv[1:]
steps = int(os.environ.get('GOAL_STEPS', '2'))
hold = os.environ.get('HOLD_GOAL_TURN') == '1'
unseen = os.environ.get('UNSEEN_STEP') == '1'
native = 'muse-goal-session'
kept = root / 'muse-goal.json'
goal = json.loads(kept.read_text()) if kept.exists() else None
# Turn ids stay unique across hosts, as Muse's are.
begun_file = root / 'muse-steps'
begun = int(begun_file.read_text()) if begun_file.exists() else 0
running = None      # the turn running now
announced = True    # whether its turn/started was sent
steps_done = 0
counter = [0]

if '--version' in args:
    print('1.3.0')
    sys.exit(0)


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def reject(q, reason):
    send({'jsonrpc': '2.0', 'id': q['id'], 'error': {
        'code': -32030,
        'message': f"{q['method']} command {q['params'].get('commandId')} rejected: {reason}",
        'data': {'commandId': q['params'].get('commandId'), 'kind': 'commandRejected',
                 'reason': reason, 'retryable': False}}})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


def record(entry):
    with open(root / 'calls.jsonl', 'a') as calls:
        calls.write(json.dumps(entry) + '\n')


def goal_changed():
    if goal:
        kept.write_text(json.dumps(goal))
    else:
        kept.unlink(missing_ok=True)
    notify('session/goalChanged', {'goal': goal})


def item(turn, kind, **fields):
    counter[0] += 1
    body = dict(fields, itemId=f'item-{counter[0]}', kind=kind, turnId=turn, status='completed', revision=1)
    notify('item/completed', {'item': body})


def begin(turn_id):
    """Only the first step can go unseen."""
    global running, announced, unseen
    running = turn_id
    announced, unseen = not unseen, False
    if announced:
        notify('turn/started', {'turnId': turn_id, 'commandId': turn_id})


def finish(terminal='completed'):
    """End the running turn; an active goal's next step follows at once."""
    global running
    turn, running = running, None
    notify('turn/completed', {'turnId': turn, 'terminal': terminal})
    if terminal == 'completed' and goal and goal['status'] == 'active':
        step()


def work():
    """What a step does once it has begun, unless it is held."""
    global steps_done
    steps_done += 1
    turn = running
    if steps_done >= steps:
        item(turn, 'toolCall', tool='update_goal', args='{"status":"complete"}')
        goal.update(status='complete', percentComplete=100)
        goal_changed()
        item(turn, 'agentMessage', text='Goal complete.')
    else:
        goal.update(percentComplete=50, currentWork=f'Step {steps_done}', nextWork='The rest')
        goal_changed()
        item(turn, 'agentMessage', text=f'Step {steps_done} done.')
    finish()


def next_step_id():
    global begun
    begun += 1
    begun_file.write_text(str(begun))
    return f'goal-step-{begun}'


def step():
    begin(next_step_id())
    if announced and not hold:
        work()


def wake(q):
    """Begin a step if none runs, acking with its id as Muse does."""
    if running:
        reply(q, {'commandId': q['params']['commandId'], 'status': 'accepted', 'turnId': running})
        return
    begin(next_step_id())
    reply(q, {'commandId': q['params']['commandId'], 'status': 'accepted', 'turnId': running})
    if announced and not hold:
        work()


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
        if os.environ.get('NOTICES') == '1':
            source = {'stream': {'kind': 'session'}, 'first': {'seq': 1}, 'last': {'seq': 1}}
            notify('session/modelRouteUnserved', {'commandId': 'login-1', 'installedProviderId': 'openrouter',
                                                  'modelId': 'fixture', 'providerId': 'meta',
                                                  'sourceRange': source, 'viewCursor': 'v:2'})
            notify('view/gap', {'after': 'v:2', 'next': 'v:9'})
            notify('skill/changed', {})
    elif m == 'session/resume':
        state = {'activeTurn': None, 'goal': goal, 'items': []}
        history = ({'mode': 'snapshot', 'items': None, 'snapshot': {'schemaVersion': 1, 'state': state, 'viewCursor': 'v:1'}}
                   if p.get('history') == 'snapshot' else {'mode': 'inline', 'items': [], 'snapshot': None})
        reply(q, {'session': {'sessionId': p['sessionId'], 'modelId': 'fixture', 'providerId': 'meta',
                              'activeTurnId': None, 'approvalMode': {'mode': 'promptUnmatched'}},
                  'history': history, 'pendingRequests': [], 'viewCursor': 'v:1'})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'goal/set':
        goal = {'objective': p['objective'], 'percentComplete': 0, 'status': 'active'}
        goal_changed()
        wake(q)
    elif m == 'goal/edit':
        if goal is None:
            reject(q, 'missing_goal')
        else:
            goal['objective'] = p['objective']
            goal_changed()
            if goal['status'] == 'active':
                wake(q)
            else:
                reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
    elif m in ('goal/pause', 'goal/resume', 'goal/clear'):
        if goal is None:
            reject(q, 'missing_goal')
        elif m == 'goal/clear':
            goal = None
            goal_changed()
            reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        elif goal['status'] == 'complete':
            reject(q, 'invalid_goal_state')
        elif m == 'goal/pause':
            if goal['status'] != 'paused':
                goal['status'] = 'paused'
                goal_changed()
            reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        else:
            if goal['status'] != 'active':
                goal['status'] = 'active'
                goal_changed()
            wake(q)
    elif m == 'turn/start':
        if running and p.get('ifBusy') == 'steer':
            reply(q, {'commandId': p['commandId'], 'status': 'accepted', 'turnId': running,
                      'disposition': 'steered', 'startedNewTurn': False})
            if not announced:
                # Read only now: the view stream was behind the ack.
                announced = True
                notify('turn/started', {'turnId': running, 'commandId': running})
                if not hold:
                    work()
            continue
        turn = p['commandId']
        begin(turn)
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn,
                  'disposition': 'started', 'startedNewTurn': True})
        item(turn, 'agentMessage', text='Answered.')
        finish()
    elif m == 'turn/steer':
        if running and p.get('expectedTurnId') == running:
            reply(q, {'commandId': p['commandId'], 'status': 'accepted', 'turnId': running})
        else:
            reject(q, 'turn_mismatch')
    elif m == 'turn/interrupt':
        if running and p.get('turnId') == running:
            reply(q, {'commandId': p['commandId'], 'status': 'accepted', 'turnId': running})
            if goal and goal['status'] == 'active':
                goal['status'] = 'paused'
                goal_changed()
            finish('cancelled')
        else:
            reject(q, 'turn_mismatch')
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

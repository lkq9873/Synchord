#!/usr/bin/python3
"""A `muse serve` stand-in for workflows, as Muse Code 1.3.0 behaved on
2026-09-26 with `muse-spark-1.2` at `minimal` effort. Runs no model.

Asked to spawn a subagent, the model launches a `workflow` item whose
`children[]` are its agents; the turn that launched it ends at once. The
workflow then runs: its child goes `scheduled`, `started`, `usage`,
`completed`, `terminal`; its `item/completed` carries a
`<workflow-launch-reconciled>` record with the final summary, under the turn
that launched it; and Muse begins a turn of its own about the result.
`workflow/cancel` ends a running one as `cancelled`, likewise followed by a
turn Muse begins. `workflow/pause` holds one, as Muse Code 1.4.4 folds it on
2026-10-10: the item stays `inProgress` with `paused`, its child cancelled,
and no turn follows. `workflow/childControl` retry restarts the live child
at its latest attempt, as 1.4.4 answers on 2026-10-11: accepted, the attempt
folds to `usage` and the next starts; anything else is refused
(`stale_attempt`, `invalid_target`, `missing_run`).

HOLD_WORKFLOW=1: a workflow runs until it is cancelled or paused.
STALL_WORKFLOW=1: the run is over server-side but its items still show
  it live, as the 1.4.6 resume race leaves it: `workflow/childControl`
  and `workflow/pause` refuse `already_terminal`, with nothing after.
MUSE_VERSION=x.y.z: the serverInfo version (default 1.3.0).
`workflow/resume` continues a held run under its id, as Muse Code 1.4.6
folds it on 2026-10-12: the held item unpauses without settling, a
reconciler item completes at once with no children, and a continuation
item relaunches the child as attempt 2 and completes with PEAR.
SUBAGENT=1: the model spawns a subagent instead, as it did on a full-access
  host: `subagent_spawn`, a `subagent` item going `accepted`, `running`, then
  `resultReady` with its result while the item stays `inProgress`, and
  `subagent_wait` returning it, all within the turn.
HOLD_SUBAGENT=1: the subagent runs until `subagent/stop`.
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
hold = os.environ.get('HOLD_WORKFLOW') == '1'
stall = os.environ.get('STALL_WORKFLOW') == '1'
subagent = os.environ.get('SUBAGENT') == '1'
hold_subagent = os.environ.get('HOLD_SUBAGENT') == '1'
version = os.environ.get('MUSE_VERSION', '1.3.0')
native = 'muse-workflow-session'
out = threading.Lock()
state = {'turn': None, 'begun': 0, 'running': None, 'paused': None}
RUN = 'workflow-run-model-tool-call_01a0db61'
CHILD = '01a0db61-91d4-7100-b476-ba0059b256c8'
CHILD2 = '01a0db61-91d4-7100-b476-ba0059b256c9'

if '--version' in sys.argv[1:]:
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


def workflow(turn, revision, status, children, message=None, paused=False, item_id='workflow-item-1',
             resume_from=None):
    item = {'children': children, 'entryId': 'generated.model-chosen',
            'fallbackText': 'Workflow: model-chosen generated workflow', 'itemId': item_id,
            'kind': 'workflow', 'revision': revision, 'scriptId': 'generated.workflow.generated.model-chosen',
            'status': status, 'triggerSource': 'guidanceAuto', 'turnId': turn, 'workflowRunId': RUN}
    if message:
        item['message'] = message
    if paused:
        item['paused'] = True
    if resume_from:
        item['resumeFromRunId'] = resume_from
    method = 'item/started' if revision == 1 else ('item/updated' if status == 'inProgress' else 'item/completed')
    notify(method, {'item': item})


def muse_turn(text):
    state['begun'] += 1
    turn = f'muse-turn-{state["begun"]}'
    notify('turn/started', {'turnId': turn, 'commandId': turn})
    notify('item/completed', {'item': {'itemId': f'message-{turn}', 'kind': 'agentMessage', 'turnId': turn,
                                       'status': 'completed', 'revision': 1, 'text': text}})
    notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})


def child(turn, revision, control, **fields):
    item = dict(fields, agentPath='main/responder/1', controlStatus=control, depth=1,
                itemId='subagent-item-1', kind='subagent', objective='Reply with the single word PONG.',
                revision=revision, role='responder', status=fields.pop('status', 'inProgress'),
                subagentId='subagent-1', turnId=turn)
    notify('item/started' if revision == 1 else 'item/updated', {'item': item})


def tool(turn, item_id, name, args, output=None):
    base = {'itemId': item_id, 'kind': 'toolCall', 'tool': name, 'args': json.dumps(args), 'turnId': turn}
    notify('item/started', {'item': dict(base, revision=1, status='inProgress')})
    if output is not None:
        notify('item/completed', {'item': dict(base, revision=2, status='completed', visibleOutput=output)})


def spawn(turn):
    tool(turn, 'spawn-1', 'subagent_spawn', {'objective': 'Reply with the single word PONG.', 'role': 'responder'},
         json.dumps({'status': 'accepted', 'subagent_id': 'subagent-1'}))
    child(turn, 1, 'accepted')
    child(turn, 2, 'running', childSessionId='child-session-1')
    state['running'] = turn
    if hold_subagent:
        tool(turn, 'wait-1', 'subagent_wait', {'subagent_id': 'subagent-1'})
        return
    threading.Timer(0.2, answer, args=(turn,)).start()


def answer(turn, stopped=False):
    if state['running'] is None:
        return
    state['running'] = None
    if stopped:
        child(turn, 5, 'resultReady', durationMs=8542,
              result={'artifactRefs': [], 'evidenceRefs': [], 'errorKind': 'cancelled',
                      'summary': 'Child task cancelled: subagent attempt stopped: Stopped from Synchord'})
        notify('item/completed', {'item': {'itemId': 'wait-1', 'kind': 'toolCall', 'tool': 'subagent_wait',
                                           'args': '{}', 'turnId': turn, 'revision': 2, 'status': 'completed',
                                           'visibleOutput': '{"status":"stopped"}'}})
        text = 'The subagent was stopped.'
    else:
        result = {'artifactRefs': [], 'evidenceRefs': [], 'summary': 'PONG', 'text': 'PONG'}
        child(turn, 4, 'running', durationMs=2397, usage={'inputTokens': 14251, 'outputTokens': 19})
        child(turn, 5, 'resultReady', durationMs=2397, usage={'inputTokens': 14251, 'outputTokens': 19},
              result=result)
        tool(turn, 'wait-1', 'subagent_wait', {'subagent_id': 'subagent-1'}, '{"status":"ready","summary":"PONG"}')
        text = 'PONG'
    notify('item/completed', {'item': {'itemId': f'message-{turn}', 'kind': 'agentMessage', 'turnId': turn,
                                       'status': 'completed', 'revision': 1, 'text': text}})
    notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})


def reconciled(status, summary):
    record = {'agents_activity': [{'agent': CHILD, 'duration_ms': 1879, 'tool_calls': 0}],
              'final_summary': {'status': status, 'summary': summary}, 'latest_failure': None,
              'type': 'workflow_launch_reconciled'}
    return f'<workflow-launch-reconciled>{json.dumps(record)}</workflow-launch-reconciled>'


def run(turn):
    workflow(turn, 2, 'inProgress', [{'attempt': 1, 'childId': CHILD, 'status': 'scheduled'}])
    workflow(turn, 3, 'inProgress', [{'attempt': 1, 'childId': CHILD, 'status': 'started'}])
    if hold:
        return
    usage = {'inputTokens': 9857, 'outputTokens': 84, 'cachedTokens': 5105}
    workflow(turn, 4, 'inProgress', [{'attempt': 1, 'childId': CHILD, 'status': 'usage', 'usage': usage}])
    finish(turn, 'completed', 'PONG', usage)


def finish(turn, status, summary, usage=None):
    if state['running'] is None:
        return
    state['running'] = None
    child = {'attempt': 1, 'childId': CHILD, 'durationMs': 1879, 'status': 'terminal', 'terminal': status}
    if usage:
        child['usage'] = usage
    workflow(turn, 7, status, [child], reconciled(status, summary))
    muse_turn(summary if status == 'completed' else 'The workflow was cancelled.')


def resume_finish(turn):
    if state['running'] is None:
        return
    state['running'] = None
    usage = {'inputTokens': 9857, 'outputTokens': 84, 'cachedTokens': 5105}
    workflow(turn, 3, 'inProgress',
             [{'attempt': 2, 'childId': CHILD2, 'status': 'usage', 'usage': usage}],
             item_id='workflow-item-3', resume_from=RUN)
    child = {'attempt': 2, 'childId': CHILD2, 'durationMs': 1879, 'status': 'terminal',
             'terminal': 'completed', 'usage': usage}
    workflow(turn, 4, 'completed', [child], reconciled('completed', 'PEAR'),
             item_id='workflow-item-3', resume_from=RUN)
    muse_turn('PEAR')


for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    record({'request': q})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': version}})
    elif m == 'initialized':
        pass
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'turn/start':
        turn = p['commandId']
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn,
                  'disposition': 'started', 'startedNewTurn': True})
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        if subagent:
            spawn(turn)
            continue
        workflow(turn, 1, 'inProgress', [])
        state['running'] = turn
        state['ever'] = True
        notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
        threading.Timer(0.2, run, args=(turn,)).start()
    elif m == 'subagent/stop':
        reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        if p.get('subagentId') == 'subagent-1' and state['running']:
            answer(state['running'], stopped=True)
    elif m == 'workflow/cancel':
        reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        if p.get('workflowRunId') == RUN and state['running']:
            finish(state['running'], 'cancelled', 'cancelled')
    elif m == 'workflow/pause':
        if stall and p.get('workflowRunId') == RUN:
            send({'jsonrpc': '2.0', 'id': q['id'],
                  'error': {'code': -32030,
                            'message': 'workflow/pause command %s rejected: already_terminal' % p.get('commandId'),
                            'data': {'commandId': p.get('commandId'), 'kind': 'commandRejected',
                                     'reason': 'already_terminal', 'retryable': False}}})
            continue
        reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        if p.get('workflowRunId') == RUN and state['running']:
            turn = state['running']
            state['running'] = None
            state['paused'] = turn
            workflow(turn, 5, 'inProgress',
                     [{'attempt': 1, 'childId': CHILD, 'status': 'terminal', 'terminal': 'cancelled'}],
                     paused=True)
    elif m == 'workflow/resume':
        reply(q, {'commandId': p['commandId'], 'status': 'accepted', 'turnId': p['commandId']})
        if p.get('workflowRunId') == RUN and state['paused']:
            turn = state['paused']
            state['paused'] = None
            state['running'] = turn
            # The resume drives a turn; the stub keeps the launch turn
            # but the new items belong to the resume turn, as on 1.4.6.
            resume_turn = p['commandId']
            state['resume_turn'] = resume_turn
            notify('turn/started', {'turnId': resume_turn, 'commandId': resume_turn})
            workflow(turn, 6, 'inProgress',
                     [{'attempt': 1, 'childId': CHILD, 'status': 'terminal', 'terminal': 'cancelled'}])
            routing = ('<workflow-launch-reconciled>{"child_work_started": false, '
                       '"deferred_to_background": true, "final_summary": null, '
                       '"latest_failure": {"error": "workflow_child_recovered_route_already_settled"}, '
                       '"type": "workflow_launch_reconciled"}')
            workflow(resume_turn, 1, 'inProgress', [], item_id='workflow-item-2', resume_from=RUN)
            workflow(resume_turn, 2, 'completed', [], routing, item_id='workflow-item-2', resume_from=RUN)
            workflow(resume_turn, 1, 'inProgress', [], item_id='workflow-item-3', resume_from=RUN)
            workflow(resume_turn, 2, 'inProgress',
                     [{'attempt': 2, 'childId': CHILD2, 'status': 'started'}],
                     item_id='workflow-item-3', resume_from=RUN)
            notify('turn/completed', {'turnId': resume_turn, 'terminal': 'completed'})
            if os.environ.get('RESUME_HOLD') != '1':
                threading.Timer(0.3, resume_finish, args=(resume_turn,)).start()
    elif m == 'workflow/childControl':
        attempt = state.get('attempt', 1)
        if stall and p.get('workflowRunId') == RUN:
            reason = 'already_terminal'
        elif p.get('workflowRunId') != RUN or not state.get('ever'):
            reason = 'missing_run'
        elif not state['running']:
            reason = 'invalid_target'
        elif p.get('childId') != CHILD or p.get('action') != 'retry':
            reason = 'invalid_target'
        elif p.get('attempt') != attempt:
            reason = 'stale_attempt'
        else:
            reason = None
        if reason is None:
            reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
            state['attempt'] = attempt + 1
            rev = state.get('rev', 10)
            state['rev'] = rev + 1
            usage = {'inputTokens': 9857, 'outputTokens': 84, 'cachedTokens': 5105}
            workflow(state['running'], rev, 'inProgress',
                     [{'attempt': attempt, 'childId': CHILD, 'status': 'usage', 'usage': usage},
                      {'attempt': attempt + 1, 'childId': CHILD, 'status': 'started'}])
        else:
            send({'jsonrpc': '2.0', 'id': q['id'],
                  'error': {'code': -32030,
                            'message': 'workflow/childControl command %s rejected: %s' % (p.get('commandId'), reason),
                            'data': {'commandId': p.get('commandId'), 'kind': 'commandRejected',
                                     'reason': reason, 'retryable': False}}})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

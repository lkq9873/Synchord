#!/usr/bin/python3
"""A Codex app-server stand-in for agent-led delegation. Runs no model.

As a lead, a prompt `delegate:{"calls":[...]}` makes it call its dynamic tool
`synchord_team` with each entry of `calls` in order, the way Codex does: an
`item/tool/call` request to the client for the running turn, one at a time,
then a closing reply.

For a thread begun without the tool, the block-lead tests drive a fenced
delegation reply. The stream can wait for the first head before sending the
second entry, or stop halfway through it.

As a head, any other prompt is answered with a report naming its first line;
a prompt containing HOLD keeps working until it is interrupted, or until a
steer mentions its time budget, when it wraps up with a report -- unless the
prompt also says DEAF. Lines `EDIT <path> :: <text>` and `DELETE <path>` in a
head's prompt change files under the thread's `cwd` first.

Writes codex-threads.jsonl (every thread/start and thread/resume),
codex-turns.jsonl (every turn/start's text, developer context, model, effort
and approval policy) and team-results.jsonl (every call and its answer) under
$HOME.
"""
import json
import os
import sys
import threading
import time
from pathlib import Path

if '--version' in sys.argv:
    print('0.155.1-team-fixture')
    sys.exit(0)

root = Path(os.environ['HOME'])
lock = threading.Lock()
answers = {}
answered = threading.Condition()
next_request = [700]
# Several conversations share one app-server, as Codex's does: each thread
# has its own id, folder, running turn and signals.
threads = {}
started = [0]


def state(thread):
    with lock:
        return threads.setdefault(thread, {'cwd': None, 'turn': None,
                                           'interrupted': threading.Event(), 'wrap_up': threading.Event()})


def log(name, value):
    with (root / name).open('a') as out:
        out.write(json.dumps(value) + '\n')


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def reply(frame, result):
    send({'jsonrpc': '2.0', 'id': frame['id'], 'result': result})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})


def say(thread, turn, text):
    notify('item/agentMessage/delta', {'threadId': thread, 'turnId': turn, 'itemId': f'msg-{turn}', 'delta': text})


def complete(thread, turn, status='completed'):
    state(thread)['turn'] = None
    notify('turn/completed', {'threadId': thread, 'turn': {'id': turn, 'status': status}})


def lead(thread, turn, script):
    for index, call in enumerate(script.get('calls', [])):
        call_id = f'team-call-{turn}-{index}'
        next_request[0] += 1
        request_id = next_request[0]
        item = {'id': call_id, 'type': 'dynamicToolCall', 'tool': 'synchord_team', 'arguments': call}
        notify('item/started', {'threadId': thread, 'turnId': turn, 'item': dict(item, status='inProgress')})
        send({'jsonrpc': '2.0', 'id': request_id, 'method': 'item/tool/call',
              'params': {'threadId': thread, 'turnId': turn, 'callId': call_id,
                         'tool': 'synchord_team', 'arguments': call}})
        with answered:
            answered.wait_for(lambda: request_id in answers)
            answer = answers[request_id]
        log('team-results.jsonl', {'call': call, 'answer': answer})
        notify('item/completed', {'threadId': thread, 'turnId': turn, 'item': dict(
            item, status='completed', success=answer.get('success', False),
            contentItems=answer.get('contentItems', []))})
    say(thread, turn, 'Lead done.')
    complete(thread, turn)


def block_lead(thread, turn, text):
    first_line = text.partition('\n')[0].lower()
    if 'delegate by block' in first_line:
        say(thread, turn, 'Splitting the work.\n\n```hydra\n'
            '[{"agent": "codex", "title": "Parser", "brief": "Fix the parser."},\n'
            ' {"agent": "Muse Code", "title": "Docs", "brief": "Write the docs."}]\n```\n')
    elif 'stream delegation' in first_line:
        say(thread, turn, 'Splitting the work.\n\n```hydra\n'
            '[{"member": "codex-1", "title": "Parser", "brief": "Fix the parser."},\n')
        deadline = time.monotonic() + 20
        started = False
        turns = root / 'codex-turns.jsonl'
        while not started and time.monotonic() < deadline:
            started = 'Fix the parser.' in turns.read_text()
            time.sleep(0.05)
        log('block-stream.jsonl', {'memberStartedWhileStreaming': started})
        if 'then hold' in first_line:
            say(thread, turn, ' {"member": "codex-2", "title": "Do')
            state(thread)['interrupted'].wait(timeout=30)
            complete(thread, turn, 'interrupted')
            return
        say(thread, turn, ' {"member": "codex-2", "title": "Docs", "brief": "Write the docs."}]\n```\n')
    else:
        say(thread, turn, 'Integrated the reports.')
    complete(thread, turn)


def edit(thread, text):
    base = Path(state(thread)['cwd'] or os.getcwd())
    for line in text.splitlines():
        if line.startswith('EDIT ') and ' :: ' in line:
            path, content = line[len('EDIT '):].split(' :: ', 1)
            target = base / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content + '\n')
        elif line.startswith('DELETE '):
            (base / line[len('DELETE '):]).unlink(missing_ok=True)


def head(thread, turn, text):
    edit(thread, text)
    signals = state(thread)
    # The brief alone: Synchord's footer names the lead conversation, whose
    # title (its first words) may say anything.
    brief = text.split('\n\n---\n', 1)[0]
    if 'HOLD' in brief:
        while not signals['interrupted'].is_set():
            if signals['wrap_up'].is_set() and 'DEAF' not in brief:
                say(thread, turn, 'Codex head report: wrapped up when told to.')
                complete(thread, turn)
                return
            time.sleep(0.02)
        complete(thread, turn, 'interrupted')
        return
    first = text.strip().splitlines()[0] if text.strip() else ''
    say(thread, turn, f'Codex head report: {first}')
    complete(thread, turn)


turns = 0
for line in sys.stdin:
    frame = json.loads(line)
    method, params = frame.get('method'), frame.get('params', {})
    if method is None and 'id' in frame:
        with answered:
            answers[frame['id']] = frame.get('result', {'success': False, 'error': frame.get('error')})
            answered.notify_all()
    elif method == 'initialize':
        reply(frame, {'userAgent': 'team-fixture'})
    elif method == 'model/list':
        reply(frame, {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low',
                                'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]},
                               {'model': 'fixture-deep', 'displayName': 'Fixture deep', 'defaultReasoningEffort': 'low',
                                'supportedReasoningEfforts': [{'reasoningEffort': 'low'}, {'reasoningEffort': 'high'}]}]})
    elif method in ('thread/start', 'thread/resume'):
        if method == 'thread/resume':
            thread = params.get('threadId') or f'codex-thread-{os.getpid()}'
        else:
            started[0] += 1
            thread = f'codex-thread-{os.getpid()}' + ('' if started[0] == 1 else f'-{started[0]}')
        signals = state(thread)
        signals['cwd'] = params.get('cwd') or signals['cwd']
        log('codex-threads.jsonl', {'method': method, 'thread': thread, 'params': params})
        reply(frame, {'thread': {'id': thread, 'status': {'type': 'idle'}}, 'model': params.get('model') or 'fixture',
                      'approvalPolicy': 'never', 'approvalsReviewer': 'user',
                      'sandbox': {'type': 'dangerFullAccess'}})
    elif method == 'thread/goal/get':
        reply(frame, {'goal': None})
    elif method == 'turn/start':
        text = next((part.get('text', '') for part in params.get('input', []) if part.get('type') == 'text'), '')
        log('codex-turns.jsonl', {'text': text, 'context': params.get('additionalContext'),
                                  'thread': params.get('threadId'),
                                  'cwd': params.get('cwd') or state(params.get('threadId'))['cwd'],
                                  'model': params.get('model'), 'effort': params.get('effort'),
                                  'sandboxPolicy': params.get('sandboxPolicy'),
                                  'approvalPolicy': params.get('approvalPolicy'),
                                  'approvalsReviewer': params.get('approvalsReviewer')})
        turns += 1
        turn = f'turn-{turns}'
        thread = params.get('threadId')
        signals = state(thread)
        signals['turn'] = turn
        signals['interrupted'].clear()
        signals['wrap_up'].clear()
        reply(frame, {'turn': {'id': turn, 'status': 'inProgress'}})
        notify('turn/started', {'threadId': thread, 'turn': {'id': turn, 'status': 'inProgress'}})
        first_line = text.partition('\n')[0].lower()
        if text.startswith('delegate:'):
            threading.Thread(target=lead, args=(thread, turn, json.loads(text[len('delegate:'):])), daemon=True).start()
        elif (text.startswith('Reports from your heads') or 'delegate by block' in first_line
              or 'stream delegation' in first_line):
            threading.Thread(target=block_lead, args=(thread, turn, text), daemon=True).start()
        else:
            threading.Thread(target=head, args=(thread, turn, text), daemon=True).start()
    elif method == 'turn/interrupt':
        reply(frame, {})
        state(params.get('threadId'))['interrupted'].set()
    elif method == 'turn/steer':
        thread = params.get('threadId')
        signals = state(thread)
        if signals['turn'] is None or params.get('expectedTurnId') != signals['turn']:
            send({'jsonrpc': '2.0', 'id': frame['id'], 'error': {'code': -32600, 'message': 'no active turn to steer'}})
            continue
        text = next((part.get('text', '') for part in params.get('input', []) if part.get('type') == 'text'), '')
        log('codex-steers.jsonl', {'thread': thread, 'text': text})
        reply(frame, {'turnId': signals['turn']})
        if 'time budget' in text:
            signals['wrap_up'].set()
    elif method == 'thread/shellCommand':
        log('codex-shell.jsonl', {'thread': params.get('threadId'), 'command': params.get('command')})
        reply(frame, {})
    elif 'id' in frame:
        reply(frame, {})

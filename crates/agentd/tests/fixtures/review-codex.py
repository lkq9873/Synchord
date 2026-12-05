#!/usr/bin/python3
"""A Codex app-server stand-in for cross-Agent review. Runs no model.

Lines of a prompt act before the reply: `EDIT <path> :: <text>` writes a
file under the thread's cwd, `DELETE <path>` removes one, and
`RUN <command> => <exit code> :: <output>` reports a command that ended with
that code, as Codex's commandExecution item does. A prompt holding HOLD keeps
working until it is interrupted.

A prompt that is a Synchord review request is answered as a reviewer, with
findings naming the round and the Git tree it was sent; any other with
`Implemented: <its first line>`. Every turn's text is appended to
codex-turns.jsonl under $HOME.

A thread keeps the folder it started in, as Codex does: `thread/resume`
carries only the thread's id, so each thread's cwd is kept in
review-codex-threads.json under $HOME. Without one, nothing is written.
"""
import json
import os
import re
import sys
import threading
from pathlib import Path

if '--version' in sys.argv:
    print('0.155.1-review-fixture')
    sys.exit(0)

root = Path(os.environ['HOME'])
lock = threading.Lock()
thread_id = f'codex-review-thread-{os.getpid()}'
workspace = {'cwd': None}
interrupted = threading.Event()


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


def remember(thread, cwd):
    path = root / 'review-codex-threads.json'
    known = json.loads(path.read_text()) if path.exists() else {}
    if cwd:
        known[thread] = cwd
        path.write_text(json.dumps(known))
    return known.get(thread)


def act(turn, text):
    base = Path(workspace['cwd']) if workspace['cwd'] else None
    # A stand-in writes only in the test's own folder.
    if base is not None and not base.resolve().is_relative_to(root.resolve()):
        base = None
    for index, line in enumerate(text.splitlines()):
        if base is None and (line.startswith('EDIT ') or line.startswith('DELETE ')):
            continue
        if line.startswith('EDIT ') and ' :: ' in line:
            path, content = line[len('EDIT '):].split(' :: ', 1)
            target = base / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content + '\n')
        elif line.startswith('DELETE '):
            (base / line[len('DELETE '):]).unlink(missing_ok=True)
        elif line.startswith('RUN ') and ' => ' in line:
            command, rest = line[len('RUN '):].split(' => ', 1)
            code, _, output = rest.partition(' :: ')
            item = {'type': 'commandExecution', 'id': f'cmd-{turn}-{index}', 'command': command,
                    'cwd': str(base or ''), 'status': 'inProgress'}
            notify('item/started', {'threadId': thread_id, 'turnId': turn, 'item': item})
            notify('item/completed', {'threadId': thread_id, 'turnId': turn, 'item': dict(
                item, status='completed' if int(code) == 0 else 'failed',
                aggregatedOutput=output + '\n', exitCode=int(code), durationMs=5)})


def answer(turn, text):
    act(turn, text)
    if 'HOLD' in text:
        interrupted.wait()
        notify('turn/completed', {'threadId': thread_id, 'turn': {'id': turn, 'status': 'interrupted'}})
        return
    first = text.strip().splitlines()[0] if text.strip() else ''
    request = re.search(r'Synchord review request · round (\d+)', text)
    if request:
        tree = re.search(r'Git tree ([0-9a-f]+)', text)
        body = f'Findings (round {request.group(1)}): {first}. Reviewed tree {tree.group(1) if tree else "none"}.'
    else:
        body = f'Implemented: {first}'
    notify('item/agentMessage/delta', {'threadId': thread_id, 'turnId': turn, 'itemId': f'msg-{turn}', 'delta': body})
    notify('turn/completed', {'threadId': thread_id, 'turn': {'id': turn, 'status': 'completed'}})


turns = 0
for line in sys.stdin:
    frame = json.loads(line)
    method, params = frame.get('method'), frame.get('params', {})
    if method == 'initialize':
        reply(frame, {'userAgent': 'review-fixture'})
    elif method == 'model/list':
        reply(frame, {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low',
                                'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]})
    elif method in ('thread/start', 'thread/resume'):
        if method == 'thread/resume':
            thread_id = params.get('threadId') or params.get('id') or thread_id
        workspace['cwd'] = remember(thread_id, params.get('cwd')) or workspace['cwd']
        reply(frame, {'thread': {'id': thread_id, 'status': {'type': 'idle'}}, 'model': params.get('model') or 'fixture',
                      'approvalPolicy': 'never', 'approvalsReviewer': 'user',
                      'sandbox': {'type': 'dangerFullAccess'}})
    elif method == 'thread/goal/get':
        reply(frame, {'goal': None})
    elif method == 'turn/start':
        text = next((part.get('text', '') for part in params.get('input', []) if part.get('type') == 'text'), '')
        log('codex-turns.jsonl', {'thread': thread_id, 'text': text})
        turns += 1
        turn = f'turn-{turns}'
        interrupted.clear()
        reply(frame, {'turn': {'id': turn, 'status': 'inProgress'}})
        notify('turn/started', {'threadId': thread_id, 'turn': {'id': turn, 'status': 'inProgress'}})
        threading.Thread(target=answer, args=(turn, text), daemon=True).start()
    elif method == 'turn/interrupt':
        reply(frame, {})
        interrupted.set()
    elif 'id' in frame:
        reply(frame, {})

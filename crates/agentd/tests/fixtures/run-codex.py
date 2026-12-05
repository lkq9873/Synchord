#!/usr/bin/python3
"""Shared Codex app-server peer for service-owned runs; no vendor/model use.

Models exercise completed, failed, held and malformed verdicts. Every request
is recorded in the test HOME; writes are refused under a readOnly sandbox.
"""
import json
import os
import sys
import threading
import uuid
from pathlib import Path

if '--version' in sys.argv:
    print('0.162.1-run-fixture')
    sys.exit(0)

root = Path(os.environ['HOME'])
lock = threading.RLock()
threads = {}
held = {}


def send(frame):
    with lock:
        print(json.dumps(frame), flush=True)


def reply(frame, result):
    send({'jsonrpc': '2.0', 'id': frame['id'], 'result': result})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})


def log(frame):
    with lock:
        with (root / 'run-codex-requests.jsonl').open('a') as out:
            out.write(json.dumps(frame) + '\n')


def remember():
    with lock:
        (root / 'run-codex-threads.json').write_text(json.dumps(threads))


def answer(thread, turn, params):
    model = params.get('model', 'fixture')
    text = ''.join(p.get('text', '') for p in params.get('input', []) if p.get('type') == 'text')
    readonly = params.get('sandboxPolicy', {}).get('type') == 'readOnly'
    base = Path(threads[thread]['cwd'])
    if model == 'hold':
        held[(thread, turn)].wait()
        status = 'interrupted'
        body = ''
    elif model == 'fail':
        status = 'failed'
        body = 'Fixture failure'
    else:
        if not readonly:
            if text.startswith('Synchord review loop revision'):
                (base / 'candidate.txt').write_text('revised\n')
            for line in ([] if text.startswith('Synchord review loop revision') else text.splitlines()):
                if line.startswith('EDIT ') and ' :: ' in line:
                    path, content = line[5:].split(' :: ', 1)
                    target = base / path
                    assert target.resolve().is_relative_to(root.resolve())
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_text(content + '\n')
                if line.startswith('DELETE '):
                    (base / line[7:]).unlink(missing_ok=True)
            if model == 'bad':
                (base / 'candidate.txt').write_text('bad\n')
        if text.startswith('Synchord competition judgment'):
            assert readonly and params.get('approvalPolicy') == 'never'
            members = json.loads(text.split('last messages):\n', 1)[1].split('\n\nRead the worktrees', 1)[0])
            body = 'No structured verdict' if model == 'invalid' else json.dumps({'ranking': [
                {'memberId': m['memberId'], 'rank': len(members) - i,
                 'reason': f"{m['memberId']}: candidate.txt; check stdout is {m.get('check', {}) and m.get('check', {}).get('stdoutTail', '')}"}
                for i, m in enumerate(members)]})
        elif text.startswith('Synchord discussion'):
            body = f'Discussion reply {thread}: @m2 is plain text.'
        else:
            body = 'Implemented: ' + text.splitlines()[0]
        status = 'completed'
    if body:
        notify('item/agentMessage/delta', {'threadId': thread, 'turnId': turn, 'itemId': 'msg-' + turn, 'delta': body})
    notify('turn/completed', {'threadId': thread, 'turn': {'id': turn, 'status': status}})


for raw in sys.stdin:
    frame = json.loads(raw)
    log(frame)
    method, params = frame.get('method'), frame.get('params', {})
    if method == 'initialize':
        reply(frame, {'userAgent': 'run-fixture'})
    elif method == 'model/list':
        reply(frame, {'data': [{'model': m, 'displayName': m, 'defaultReasoningEffort': 'low',
                               'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}
                              for m in ['fixture', 'bad', 'hold', 'fail', 'judge', 'invalid']]})
    elif method in ('thread/start', 'thread/resume'):
        with lock:
            if not threads and (root / 'run-codex-threads.json').exists():
                threads.update(json.loads((root / 'run-codex-threads.json').read_text()))
            thread = params.get('threadId') or params.get('id') or 'thread-' + uuid.uuid4().hex
            saved = threads.get(thread, {})
            cwd = params.get('cwd') or saved.get('cwd')
            roots = params.get('runtimeWorkspaceRoots') or saved.get('roots') or [cwd]
            threads[thread] = {'cwd': cwd, 'roots': roots, 'model': params.get('model', 'fixture')}
            remember()
        reply(frame, {'thread': {'id': thread, 'status': {'type': 'idle'}}, 'model': params.get('model', 'fixture'),
                      'approvalPolicy': 'never', 'approvalsReviewer': 'user', 'sandbox': {'type': 'dangerFullAccess'}})
    elif method == 'thread/goal/get':
        reply(frame, {'goal': None})
    elif method == 'thread/read' and params.get('threadId') in threads:
        thread = params['threadId']
        state = threads[thread]
        reply(frame, {'thread': {'id': thread, 'cwd': state.get('last_cwd', state['cwd']), 'environments': [
            {'environmentId': 'local', 'cwd': state['cwd'], 'runtimeWorkspaceRoots': state['roots']}]}})
    elif method == 'thread/settings/update' and (params.get('cwd') or params.get('environments')):
        if (root / 'deny-directory-change').is_file() and params.get('cwd', '').endswith('nested'):
            send({'jsonrpc': '2.0', 'id': frame['id'],
                  'error': {'code': -32000, 'message': 'fixture refused new working directory'}})
            continue
        with lock:
            state = threads[params['threadId']]
            state['last_cwd'] = state['cwd']
            state['cwd'] = params.get('cwd', state['cwd'])
            if params.get('environments'):
                state['roots'] = params['environments'][0]['runtimeWorkspaceRoots']
            remember()
        reply(frame, {})
    elif method == 'config/read':
        reply(frame, {'layers': [{'config': {'mcp_servers': {
            name: {'enabled': True, 'command': 'must-not-run'}
            for name in ['write-server', 'server.with.dot', 'server"with"quotes']
        }}}]})
    elif method == 'turn/start':
        thread, turn = params['threadId'], 'turn-' + uuid.uuid4().hex
        held[(thread, turn)] = threading.Event()
        reply(frame, {'turn': {'id': turn, 'status': 'inProgress'}})
        notify('turn/started', {'threadId': thread, 'turn': {'id': turn, 'status': 'inProgress'}})
        threading.Thread(target=answer, args=(thread, turn, params), daemon=True).start()
    elif method == 'turn/interrupt':
        held.get((params.get('threadId'), params.get('turnId')), threading.Event()).set()
        reply(frame, {})
    elif 'id' in frame:
        reply(frame, {})

#!/usr/bin/python3
"""A Claude Code stand-in for cross-Agent review. Runs no model.

Lines of a prompt act before the reply: `EDIT <path> :: <text>` writes a
file under the working directory, `DELETE <path>` removes one, and
`RUN <command> => <exit code> :: <output>` reports a Bash call that ended
with that code, as Claude Code does: a failure as `Exit code N`, a success
with no code. A prompt holding HOLD keeps working until it is interrupted.

A prompt that is a Synchord review request is answered as a reviewer, with
findings naming the round and the Git tree it was sent; any other with
`Implemented: <its first line>`. Every turn's text is appended to
claude-turns.jsonl under $HOME.
"""
import json
import os
import re
import sys
import threading
from pathlib import Path

if '--version' in sys.argv:
    print('2.1.280 (Claude Code)')
    sys.exit(0)

HOME = Path(os.environ['HOME'])
lock = threading.Lock()
interrupted = threading.Event()


def log(name, value):
    with (HOME / name).open('a') as out:
        out.write(json.dumps(value) + '\n')


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def control(request_id, response):
    send({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': request_id, 'response': response}})


def text(body):
    send({'type': 'stream_event', 'event': {'delta': {'type': 'text_delta', 'text': body}}})


def finish(error=False):
    send({'type': 'result', 'subtype': 'error_during_execution' if error else 'success',
          'result': 'done', 'is_error': error, 'stop_reason': 'end_turn'})
    send({'type': 'system', 'subtype': 'session_state_changed', 'state': 'idle'})


def act(turn, content):
    base = Path(os.getcwd())
    # A stand-in writes only in the test's own folder.
    inside = base.resolve().is_relative_to(HOME.resolve())
    for index, line in enumerate(content.splitlines()):
        if not inside and (line.startswith('EDIT ') or line.startswith('DELETE ')):
            continue
        if line.startswith('EDIT ') and ' :: ' in line:
            path, body = line[len('EDIT '):].split(' :: ', 1)
            target = base / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(body + '\n')
        elif line.startswith('DELETE '):
            (base / line[len('DELETE '):]).unlink(missing_ok=True)
        elif line.startswith('RUN ') and ' => ' in line:
            command, rest = line[len('RUN '):].split(' => ', 1)
            code, _, output = rest.partition(' :: ')
            code = int(code)
            tool_id = f'toolu_{turn}_{index}'
            send({'type': 'assistant', 'message': {'content': [
                {'type': 'tool_use', 'id': tool_id, 'name': 'Bash', 'input': {'command': command}}]}})
            if code == 0:
                result = {'type': 'tool_result', 'tool_use_id': tool_id, 'content': output, 'is_error': False}
                reported = {'stdout': output, 'stderr': '', 'interrupted': False}
            else:
                result = {'type': 'tool_result', 'tool_use_id': tool_id,
                          'content': f'Exit code {code}\n{output}', 'is_error': True}
                reported = f'Error: Exit code {code}\n{output}'
            send({'type': 'user', 'message': {'role': 'user', 'content': [result]}, 'tool_use_result': reported})


def answer(turn, content):
    reader = '--tools' in sys.argv and sys.argv[sys.argv.index('--tools') + 1] == 'Read,Glob,Grep'
    if reader:
        assert '--strict-mcp-config' in sys.argv
        assert sys.argv[sys.argv.index('--setting-sources') + 1] == 'user'
        assert '"disableAllHooks":true' in sys.argv[sys.argv.index('--settings') + 1]
    else:
        act(turn, content)
    if 'AUTH_FAILURE' in content:
        send({'type':'result','subtype':'success','is_error':True,
              'result':'Failed to authenticate: OAuth session expired and could not be refreshed'})
        send({'type':'system','subtype':'session_state_changed','state':'idle'})
        return
    if 'HOLD' in content:
        interrupted.wait()
        finish(error=True)
        return
    loop = re.search(r'Synchord review loop · round (\d+)', content)
    if reader and loop:
        if 'LOOP_INVALID' in content:
            text('Unstructured review')
        else:
            number = int(loop.group(1))
            blocking = 'LOOP_BLOCK_ALWAYS' in content or ('LOOP_BLOCK_ONCE' in content and number == 1)
            findings = [{'file':'candidate.txt','line':1,'reason':' Exact reviewer words: candidate.txt needs revised, check stdout shows initial. '}] if blocking else []
            text(json.dumps({'blockingFindings':findings,'summary':f'Round {number}'}))
        finish()
        return
    first = content.strip().splitlines()[0] if content.strip() else ''
    request = re.search(r'Synchord review request · round (\d+)', content)
    if request:
        tree = re.search(r'Git tree ([0-9a-f]+)', content)
        text(f'Findings (round {request.group(1)}): {first}. Reviewed tree {tree.group(1) if tree else "none"}.')
    else:
        text(f'Implemented: {first}')
    finish()


log('run-claude-launches.jsonl', {'args': sys.argv[1:]})
turns = 0
for line in sys.stdin:
    try:
        frame = json.loads(line)
    except ValueError:
        continue
    if frame.get('type') == 'control_request':
        request_id = frame.get('request_id')
        subtype = frame.get('request', {}).get('subtype')
        if subtype == 'initialize':
            control(request_id, {'models': [{'value': 'default', 'displayName': 'Stand-in'}]})
        elif subtype == 'interrupt':
            control(request_id, {})
            interrupted.set()
        else:
            control(request_id, {})
        continue
    if frame.get('type') != 'user':
        continue
    content = frame.get('message', {}).get('content', '')
    if not isinstance(content, str):
        content = ''
    turns += 1
    log('claude-turns.jsonl', {'pid': os.getpid(), 'text': content})
    interrupted.clear()
    threading.Thread(target=answer, args=(turns, content), daemon=True).start()

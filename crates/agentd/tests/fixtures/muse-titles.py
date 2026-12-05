#!/usr/bin/python3
"""A `muse serve` stand-in for conversation titles, as Muse Code 1.4.6 behaved
on 2026-10-13. Runs no model.

The conversation's host answers each turn and ends it. `session/read` gives
what Muse keeps of a title: the derived `title`, which is the first prompt
verbatim, and no `name` (nobody renamed it).

The title host is the one started `serve --no-session-log` (with its file
writes and shell switched off, which this stand-in only records). `model/list`
gives three models with their release dates and none of the contributor
twins, as 1.4.6 lists them; with MUSE_LISTS_TIERS=1 each row names its effort
tiers too (`variants`), as 1.4.7's do. A turn on a session it started is
answered as
MUSE_TITLE says:
  plain (default)  an agent message: the title in quotes, with a full stop
  failed           the turn ends `failed`
  asks             a request of the client's (an approval) instead of an answer
Every title host records how it was started and what it was asked in
$HOME/title-calls.jsonl, and either host records a `session/rename` there.
"""
import json
import os
from pathlib import Path
import sys

root = Path(os.environ['HOME'])
args = sys.argv[1:]

if '--version' in args:
    print('1.4.6')
    sys.exit(0)

assert os.environ.get('MUSE_NO_AUTO_UPDATE') == '1', 'must not update while asked'
titling = '--no-session-log' in args
native = 'muse-title-session' if titling else 'muse-conversation'
answer = os.environ.get('MUSE_TITLE', 'plain')
first_prompt = [None]


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


def record(entry):
    with open(root / 'title-calls.jsonl', 'a') as calls:
        calls.write(json.dumps(entry) + '\n')


def message(turn, text):
    notify('item/completed', {'item': {'itemId': f'item-{turn}', 'kind': 'agentMessage', 'turnId': turn,
                                       'status': 'completed', 'revision': 1, 'text': text}})


if titling:
    record({'started': {'args': args, 'cwd': os.getcwd()}})

for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        if titling:
            record({'answered': q})
        continue
    m, p = q['method'], q.get('params', {})
    if titling:
        record({'request': {'method': m, 'params': p}})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.6'}})
    elif m == 'initialized':
        pass
    elif m == 'model/list':
        models = [
            {'modelId': 'muse-wonder-1.0', 'displayLabel': 'muse-wonder-1.0', 'releaseDate': '2026-10-12', 'isDefault': True},
            {'modelId': 'muse-spark-1.3', 'displayLabel': 'muse-spark-1.3', 'releaseDate': '2026-09-02'},
            {'modelId': 'muse-spark-1.2', 'displayLabel': 'muse-spark-1.2', 'releaseDate': '2026-08-05'}]
        if os.environ.get('MUSE_LISTS_TIERS') == '1':
            for model in models:
                model['variants'] = ['low', 'medium', 'high']
        reply(q, {'providerId': 'meta', 'profileId': 'tbh', 'source': 'providerCatalog', 'models': models})
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': native, 'modelId': p.get('modelId') or 'muse-wonder-1.0', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'session/rename':
        # Muse keeps a rename as the person's own name for the session.
        record({'renamed': p.get('name')})
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
    elif m == 'session/read':
        session = {'sessionId': p['sessionId']}
        if first_prompt[0] is not None:
            session['title'] = first_prompt[0]
        reply(q, {'session': session})
    elif m == 'turn/start':
        turn = p['commandId']
        text = ''.join(part.get('text', '') for part in p.get('input', []))
        if first_prompt[0] is None:
            first_prompt[0] = text
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn,
                  'disposition': 'started', 'startedNewTurn': True})
        if not titling:
            message(turn, 'Answered.')
            notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
        elif answer == 'asks':
            send({'jsonrpc': '2.0', 'id': 'approval-1', 'method': 'approval/request',
                  'params': {'sessionId': native, 'turnId': turn, 'tool': 'shell', 'command': 'ls'}})
        elif answer == 'failed':
            notify('turn/completed', {'turnId': turn, 'terminal': 'failed'})
        else:
            message(turn, '"Fix the login timeout."\n')
            notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

#!/usr/bin/python3
"""A `muse serve` stand-in for stored tool output and the user shell (Muse
Code 1.4.2's stable MSP export): one turn runs a command whose view shows the
first lines of an output Muse stores whole (`outputRef`), served a page at a
time by `item/readOutput`; `session/userShell`, granted when asked for, runs
the person's command outside any turn. Runs no model."""
import json
import os
import sys
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)

if '--version' in sys.argv[1:]:
    print('1.4.2')
    sys.exit(0)

native = 'muse-output-session'
full = ''.join(f'line {n}\n' for n in range(1, 300001))
stored = full.encode()
running_shell = {}


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    if m == 'initialize':
        requested = p.get('capabilities', {}).get('requestedCapabilities', [])
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.2'},
                  'grantedCapabilities': [c for c in requested if c == 'userShell']})
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'turn/start':
        turn = p['commandId']
        notify('turn/started', {'turnId': turn, 'commandId': turn})
        reply(q, {'commandId': turn, 'status': 'accepted', 'turnId': turn, 'disposition': 'started', 'startedNewTurn': True})
        item = {'itemId': 'tool-1', 'kind': 'toolCall', 'turnId': turn, 'status': 'completed', 'revision': 1,
                'tool': 'shell', 'args': json.dumps({'command': 'seq 300000'}),
                'visibleOutput': full[:2000],
                'outputRef': {'id': 'out-1', 'byteLen': len(stored), 'availability': 'available',
                              'kind': 'tool_output', 'uri': 'muse://outputs/out-1', 'mediaType': 'text/plain'}}
        notify('item/completed', {'item': item})
        notify('turn/completed', {'turnId': turn, 'terminal': 'completed'})
    elif m == 'session/userShell':
        # Outside any turn: the item names its command, not a turn (SS3.9).
        reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        shell = {'itemId': 'shell-1', 'kind': 'userShell', 'turnId': None, 'commandId': p['commandId'],
                 'commandText': p['commandText'], 'status': 'inProgress', 'revision': 1}
        notify('item/started', {'item': shell})
        if 'sleep' in p['commandText']:
            # A long command stays running until it is interrupted by the
            # name Muse knows it under: its command id (measured on 1.4.24).
            running_shell.update(shell)
        else:
            notify('item/completed', {'item': dict(shell, status='completed', revision=2, visibleOutput='hello\n',
                                                   exitCode=0, durationMs=5)})
    elif m == 'turn/interrupt' and running_shell:
        if p.get('turnId') in (None, running_shell['commandId']):
            reply(q, {'commandId': p.get('commandId'), 'status': 'accepted',
                      'turnId': running_shell['commandId']})
            notify('item/completed', {'item': dict(running_shell, status='cancelled', revision=2,
                                                   visibleOutput='tool cancelled', durationMs=5)})
            running_shell.clear()
        else:
            send({'jsonrpc': '2.0', 'id': q['id'], 'error': {
                'code': -32030, 'message': 'turn/interrupt rejected: missing_run',
                'data': {'kind': 'commandRejected', 'reason': 'missing_run', 'retryable': False}}})
    elif m == 'item/readOutput':
        assert p['itemId'] == 'tool-1' and p['outputRef'] == 'out-1', p
        start = p.get('offsetBytes', 0)
        length = min(p.get('lengthBytes', 6 * 1024 * 1024), 6 * 1024 * 1024)
        chunk = stored[start:start + length]
        reply(q, {'byteLen': len(chunk), 'content': chunk.decode(), 'encoding': 'utf8',
                  'eof': start + len(chunk) >= len(stored), 'mediaType': 'text/plain', 'offsetBytes': start})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})

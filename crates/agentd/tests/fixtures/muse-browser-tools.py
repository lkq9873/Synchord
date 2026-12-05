#!/usr/bin/python3
"""A `muse serve` stand-in for Synchord's session MCP tools. Runs no model.
It grants `sessionMcp` when asked, as Muse Code 1.4.1 does, keeps the
`config.mcpServers` a session starts or resumes with, and in a turn starts
the requested server as Muse would, lists its tools and calls it once.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)

root = Path(os.environ['HOME'])
args = sys.argv[1:]
native = 'muse-browser-session'
out = threading.Lock()
servers = {}
TEAM = 'synchord_team'

if '--version' in args:
    print('1.4.1')
    sys.exit(0)


def send(value):
    with out:
        print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=native)})


def record(name, entry):
    with open(root / name, 'a') as rows:
        rows.write(json.dumps(entry) + '\n')


def call_mcp(server, tool, arguments):
    env = dict(os.environ)
    env.update(server.get('env') or {})
    child = subprocess.Popen([server['command'], *server.get('args', [])], env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, text=True)
    def request(ident, method, params):
        child.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': ident, 'method': method, 'params': params}) + '\n')
        child.stdin.flush()
        while True:
            answer = json.loads(child.stdout.readline())
            if answer.get('id') == ident:
                return answer
    request(1, 'initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'muse', 'version': '0'}})
    child.stdin.write(json.dumps({'jsonrpc': '2.0', 'method': 'notifications/initialized'}) + '\n')
    child.stdin.flush()
    tools = request(2, 'tools/list', {})
    called = request(3, 'tools/call', {'name': tool, 'arguments': arguments})
    child.stdin.close()
    child.wait(timeout=10)
    return tools, called


def probe_idle_team(phase):
    if TEAM in servers:
        tools, called = call_mcp(servers[TEAM], TEAM, {'action': 'list'})
        record('muse-team-idle.jsonl', {'phase': phase, 'tools': [tool['name'] for tool in tools['result']['tools']],
                                      'result': called['result']})


def turn(turn_id, tool, arguments):
    server = servers.get(tool)
    text = 'no browser'
    if server:
        # As Muse Code 1.4.1 reports an MCP call: its result names a picture
        # without carrying it.
        item = {'itemId': 'browser-call-1', 'kind': 'toolCall', 'tool': f'mcp__{tool}__{tool}',
                'args': json.dumps(arguments), 'turnId': turn_id, 'revision': 1, 'status': 'inProgress'}
        notify('item/started', {'item': item})
        tools, called = call_mcp(server, tool, arguments)
        said = '\n'.join(block.get('text', '') if block.get('type') == 'text' else '[MCP image content: media_type=image/png, bytes=68]'
                         for block in (called.get('result') or {}).get('content', []))
        notify('item/completed', {'item': dict(item, revision=2, status='completed', visibleOutput=said)})
        record('muse-browser-calls.jsonl', {'tools': [t['name'] for t in tools['result']['tools']],
                                            'result': called.get('result')})
        text = (called.get('result') or {}).get('content', [{}])[0].get('text', '')
    notify('item/completed', {'item': {'itemId': 'message-1', 'kind': 'agentMessage', 'turnId': turn_id,
                                       'status': 'completed', 'revision': 1, 'text': text}})
    notify('turn/completed', {'turnId': turn_id, 'terminal': 'completed'})


for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    if m == 'initialize':
        asked = (p.get('capabilities') or {}).get('requestedCapabilities') or []
        record('muse-browser-hello.jsonl', {'asked': asked})
        granted = [] if (root / 'deny-session-mcp').exists() else [name for name in asked if name == 'sessionMcp']
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.1'},
                  'grantedCapabilities': granted})
    elif m == 'initialized':
        pass
    elif m in ('session/start', 'session/resume'):
        servers = (p.get('config') or {}).get('mcpServers') or {}
        record('muse-browser-sessions.jsonl', {'method': m, 'sessionId': p.get('sessionId') or native,
            'pid': os.getpid(), 'servers': {name: {
            'transport': s.get('transport'), 'command': s.get('command'), 'args': s.get('args'),
            'env': sorted((s.get('env') or {}).keys()), 'mode': s.get('mode')} for name, s in servers.items()}})
        probe_idle_team('open')
        reply(q, {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                              'approvalMode': {'mode': 'promptUnmatched'}}, 'viewCursor': ''})
    elif m == 'session/rename':
        if p.get('name') == 'Probe idle team':
            probe_idle_team('idle')
        reply(q, {})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'session/setApprovalMode':
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted', 'effectiveMode': {'mode': p.get('mode')}})
    elif m == 'turn/start':
        turn_id = p['commandId']
        reply(q, {'commandId': turn_id, 'status': 'accepted', 'turnId': turn_id,
                  'disposition': 'started', 'startedNewTurn': True})
        notify('turn/started', {'turnId': turn_id, 'commandId': turn_id})
        asked = ''.join(block.get('text', '') for block in p.get('input', []) if isinstance(block, dict))
        if asked == 'List the team roster.':
            called = (TEAM, {'action': 'list'})
        elif 'window' in asked:
            called = ('synchord_windows', {'action': 'list'})
        else:
            called = ('synchord_browser', {'action': 'screenshot' if 'screenshot' in asked else 'inspect'})
        threading.Thread(target=turn, args=(turn_id, *called), daemon=True).start()
    elif 'id' in q:
        reply(q, {})

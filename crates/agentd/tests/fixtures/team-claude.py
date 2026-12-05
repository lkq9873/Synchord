#!/usr/bin/python3
"""A Claude Code stand-in for agent-led delegation. Runs no model.

As a lead, a prompt `delegate:{"calls":[...]}` makes it do what Claude does
with an MCP tool: start the `synchord_team` server named in `--mcp-config`
(the `agentd --browser-mcp` tunnel with its environment), initialize, list
its tools, then call the tool with each entry of `calls` in order, writing a
tool_use frame before each call and a tool_result frame after it.

As a head, any other prompt is answered with a report naming its first line;
a prompt containing HOLD keeps working until it is interrupted.

Writes claude-argv.jsonl (every launch), team-tools.jsonl (the listed tools)
and team-results.jsonl (every call and its answer) under $HOME.
"""
import json
import os
import subprocess
import sys
import threading

if '--version' in sys.argv:
    print('2.1.280 (Claude Code)')
    sys.exit(0)

HOME = os.environ['HOME']
lock = threading.Lock()
interrupted = threading.Event()


def log(name, value):
    with open(os.path.join(HOME, name), 'a') as out:
        out.write(json.dumps(value) + '\n')


def send(value):
    with lock:
        print(json.dumps(value), flush=True)


def argument(name):
    args = sys.argv
    return args[args.index(name) + 1] if name in args else None


log('claude-argv.jsonl', {'pid': os.getpid(), 'argv': sys.argv[1:], 'cwd': os.getcwd()})
SERVERS = json.loads(argument('--mcp-config') or '{}').get('mcpServers', {})


def control(request_id, response):
    send({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': request_id, 'response': response}})


def text(body):
    send({'type': 'stream_event', 'event': {'delta': {'type': 'text_delta', 'text': body}}})


def finish(error=False):
    send({'type': 'result', 'subtype': 'error_during_execution' if error else 'success',
          'result': 'done', 'is_error': error, 'stop_reason': 'end_turn'})
    send({'type': 'system', 'subtype': 'session_state_changed', 'state': 'idle'})


class Mcp:
    """An MCP client over the server's stdio, as Claude Code runs one."""

    def __init__(self, config):
        env = dict(os.environ)
        env.update(config.get('env', {}))
        self.process = subprocess.Popen([config['command']] + config.get('args', []),
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        env=env, text=True)
        self.next_id = 0
        self.request('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {},
                                    'clientInfo': {'name': 'claude-stand-in', 'version': '0'}})
        self.write({'jsonrpc': '2.0', 'method': 'notifications/initialized'})

    def write(self, frame):
        self.process.stdin.write(json.dumps(frame) + '\n')
        self.process.stdin.flush()

    def request(self, method, params):
        self.next_id += 1
        request_id = self.next_id
        self.write({'jsonrpc': '2.0', 'id': request_id, 'method': method, 'params': params})
        while True:
            line = self.process.stdout.readline()
            if not line:
                return {'error': 'the MCP server closed'}
            frame = json.loads(line)
            if frame.get('id') == request_id:
                return frame

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=5)


def lead(script, turn):
    server = SERVERS.get('synchord_team')
    team = Mcp(server) if server else None
    log('team-tools.jsonl', team.request('tools/list', {}) if team else None)
    for index, call in enumerate(script.get('calls', [])):
        tool_id = f'toolu_{turn}_{index}'
        send({'type': 'assistant', 'message': {'content': [
            {'type': 'tool_use', 'id': tool_id, 'name': 'mcp__synchord_team__synchord_team', 'input': call}]}})
        if team is None:
            answer = {'error': 'no team server was configured'}
        else:
            answer = team.request('tools/call', {'name': 'synchord_team', 'arguments': call})
        log('team-results.jsonl', {'call': call, 'answer': answer})
        result = answer.get('result') or {}
        send({'type': 'user', 'message': {'role': 'user', 'content': [
            {'type': 'tool_result', 'tool_use_id': tool_id, 'content': result.get('content', []),
             'is_error': bool(result.get('isError'))}]}})
    if team:
        team.close()
    text('Lead done.')
    finish()


def head(content):
    # The brief alone: Synchord's footer names the lead conversation, whose
    # title (its first words) may say anything.
    if 'HOLD' in content.split('\n\n---\n', 1)[0]:
        interrupted.wait()
        finish(error=True)
        return
    first = content.strip().splitlines()[0] if content.strip() else ''
    text(f'Claude head report: {first}')
    finish()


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
    log('claude-turns.jsonl', {'text': content})
    turns += 1
    interrupted.clear()
    if content.startswith('delegate:'):
        threading.Thread(target=lead, args=(json.loads(content[len('delegate:'):]), turns), daemon=True).start()
    else:
        threading.Thread(target=head, args=(content,), daemon=True).start()

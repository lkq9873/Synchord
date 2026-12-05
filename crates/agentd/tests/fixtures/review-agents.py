#!/usr/bin/python3
"""Grok Build (ACP) and Muse Code (MSP) stand-ins
for cross-Agent review, chosen by the name they are installed under. Runs no
model.

As the review Codex and Claude Code stand-ins do: a prompt's `EDIT <path> ::
<text>` and `DELETE <path>` lines change files in the conversation's folder,
`RUN <command> => <exit code> :: <output>` reports a command as the Agent
does -- Grok with its exit code, Muse Code with only whether it failed --
and a prompt holding HOLD keeps working until it is cancelled. Grok names each prompt in its queue and reports it finished
before answering it, as 1.0.40 does. A review request is answered with
findings naming its round and the Git tree it was sent; anything else with
`Implemented: <first line>`. Every prompt is appended to <name>-turns.jsonl
under $HOME, and nothing is written outside it.
"""
import json
import os
import re
import sys
import threading
import uuid
from pathlib import Path
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --no-session-log --disable-write --disable-shell (muse_title.rs); this
# stand-in serves conversations. A run evaluator's host carries the same two
# disable flags without --no-session-log and is served like any other host.
if '--no-session-log' in sys.argv: sys.exit(0)

HOME = Path(os.environ['HOME'])
AGENT = Path(sys.argv[0]).name
ARGS = sys.argv[1:]
if AGENT == 'muse':
    with (HOME / 'run-muse-launches.jsonl').open('a') as out:
        out.write(json.dumps({'args': ARGS, 'dataHome': os.environ.get('XDG_DATA_HOME'), 'cwd': os.getcwd()}) + '\n')
LOCK = threading.Lock()
cancelled = threading.Event()

if '--version' in ARGS:
    print('1.0.0-review-fixture')
    sys.exit(0)


def send(value):
    with LOCK:
        print(json.dumps(value), flush=True)


def reply(frame, result):
    send({'jsonrpc': '2.0', 'id': frame['id'], 'result': result})


def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})


def log(text):
    with (HOME / f'{AGENT}-turns.jsonl').open('a') as out:
        out.write(json.dumps({'pid': os.getpid(), 'text': text}) + '\n')


def folders(session, cwd=None):
    """Each session's folder, kept across a resume as the Agents keep it."""
    path = HOME / f'review-{AGENT}-sessions.json'
    known = json.loads(path.read_text()) if path.exists() else {}
    if cwd:
        known[session] = cwd
        path.write_text(json.dumps(known))
    return known.get(session)


def act(text, base, report):
    """Apply a prompt's edits in `base`, and report its commands."""
    base = Path(base) if base else None
    if base is not None and not base.resolve().is_relative_to(HOME.resolve()):
        base = None
    for index, line in enumerate(text.splitlines()):
        if line.startswith('EDIT ') and ' :: ' in line and base is not None:
            path, content = line[len('EDIT '):].split(' :: ', 1)
            target = base / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content + '\n')
        elif line.startswith('DELETE ') and base is not None:
            (base / line[len('DELETE '):]).unlink(missing_ok=True)
        elif line.startswith('RUN ') and ' => ' in line:
            command, rest = line[len('RUN '):].split(' => ', 1)
            code, _, output = rest.partition(' :: ')
            report(index, command, int(code), output)


def answer(text):
    first = text.strip().splitlines()[0] if text.strip() else ''
    request = re.search(r'Synchord review request · round (\d+)', text)
    if request:
        tree = re.search(r'Git tree ([0-9a-f]+)', text)
        return f'Findings (round {request.group(1)}): {first}. Reviewed tree {tree.group(1) if tree else "none"}.'
    return f'Implemented: {first}'


def prompt_text(blocks):
    return ''.join(block.get('text', '') for block in blocks or [] if isinstance(block, dict) and block.get('type') == 'text')


session_id = None
holding = {}


def grok_prompt(frame, text):
    # Grok 1.0.40 names the prompt its queue runs, and reports it finished
    # before answering it.
    prompt = f'prompt-{frame["id"]}'
    notify('_x.ai/queue/changed', {'sessionId': session_id, 'entries': [], 'runningPromptId': prompt,
                                   'runningText': text, 'runningKind': 'prompt'})

    def finish(stop_reason):
        notify('_x.ai/queue/changed', {'sessionId': session_id, 'entries': []})
        notify('_x.ai/session_notification', {'sessionId': session_id, 'update': {
            'sessionUpdate': 'turn_completed', 'prompt_id': prompt, 'stop_reason': stop_reason}})
        reply(frame, {'stopReason': stop_reason, '_meta': {'totalTokens': 0, 'modelId': 'fixture', 'promptId': prompt}})

    def run(index, command, code, output):
        call = f'call-{frame["id"]}-{index}'
        notify('session/update', {'sessionId': session_id, 'update': {
            'sessionUpdate': 'tool_call', 'toolCallId': call, 'title': command, 'kind': 'execute',
            'status': 'in_progress', 'rawInput': {'command': command}}})
        notify('session/update', {'sessionId': session_id, 'update': {
            'sessionUpdate': 'tool_call_update', 'toolCallId': call, 'status': 'completed' if code == 0 else 'failed',
            'content': [{'type': 'content', 'content': {'type': 'text', 'text': output + '\n'}}],
            'rawOutput': {'exit_code': code, 'command': command}}})

    act(text, folders(session_id), run)
    if 'HOLD' in text:
        cancelled.wait()
        finish('cancelled')
        return
    notify('session/update', {'sessionId': session_id, 'update': {
        'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': answer(text)}}})
    finish('end_turn')


def muse_reply(text):
    """A Muse evaluator's structured answer, or the ordinary member reply."""
    if text.startswith('Synchord gathering'):
        members = list(dict.fromkeys(re.findall(r'"memberId":\s*"(m\d+)"', text)))
        return json.dumps({
            'summary': ' Fixture summary: the members together wrote candidate.txt. ',
            'proposedMerge': {'memberIds': members,
                              'notes': ' Fixture proposal: merge in member order. '}})
    if text.startswith('Synchord competition judgment'):
        members = list(dict.fromkeys(re.findall(r'"memberId":\s*"(m\d+)"', text)))
        return json.dumps({'ranking': [
            {'memberId': member, 'rank': index + 1,
             'reason': f'Fixture judge: {member} checked against candidate.txt.'}
            for index, member in enumerate(members)]})
    loop = re.search(r'Synchord review loop · round (\d+)', text)
    if loop:
        if 'LOOP_INVALID' in text:
            return 'Unstructured review'
        number = int(loop.group(1))
        blocking = 'LOOP_BLOCK_ALWAYS' in text or ('LOOP_BLOCK_ONCE' in text and number == 1)
        findings = [{'file': 'candidate.txt', 'line': 1, 'reason': ' Exact reviewer words: candidate.txt needs revised, check stdout shows initial. '}] if blocking else []
        return json.dumps({'blockingFindings': findings, 'summary': f'Round {number}'})
    return answer(text)


def muse_turn(turn, text):
    items = [0]

    def run(index, command, code, output):
        items[0] += 1
        item = {'itemId': f'tool-{turn}-{index}', 'kind': 'toolCall', 'tool': 'bash', 'turnId': turn,
                'args': json.dumps({'command': command})}
        notify('item/started', {'sessionId': session_id, 'item': dict(item, revision=1, status='inProgress')})
        notify('item/completed', {'sessionId': session_id, 'item': dict(
            item, revision=2, status='completed' if code == 0 else 'failed', visibleOutput=output + '\n')})

    if 'PROBE_APPROVAL' in text:
        notify('approval/requested', {'sessionId': session_id, 'approvalId': 'probe-approval-1',
                                      'turnId': turn, 'toolName': 'mcp__probe__probe_write',
                                      'currentRequirementId': {'approvalId': 'probe-approval-1', 'sourceIndex': 0},
                                      'availableChoices': [
                                          {'choiceId': 'allow_once', 'decision': 'approved', 'label': 'Allow once'},
                                          {'choiceId': 'abort', 'decision': 'abort', 'label': 'Reject'}]})
    evaluator = text.startswith(('Synchord competition judgment', 'Synchord gathering')) or 'Synchord review loop · round' in text
    if not evaluator:
        act(text, folders(session_id), run)
    if 'HOLD' in text:
        cancelled.wait()
        notify('turn/completed', {'sessionId': session_id, 'turnId': turn, 'terminal': 'cancelled'})
        return
    notify('item/completed', {'sessionId': session_id, 'item': {
        'itemId': f'message-{turn}', 'kind': 'agentMessage', 'revision': 1, 'status': 'completed',
        'turnId': turn, 'text': muse_reply(text)}})
    notify('turn/completed', {'sessionId': session_id, 'turnId': turn, 'terminal': 'completed'})


models = [{'modelId': 'fixture', 'name': 'Fixture'}]
for line in sys.stdin:
    frame = json.loads(line)
    method, params = frame.get('method'), frame.get('params', {})
    if method == 'initialize':
        reply(frame, {'schema': {'version': 1}, 'serverInfo': {'name': AGENT, 'version': '1.3.0'}, 'protocolVersion': 1,
                      'agentCapabilities': {'loadSession': True, 'promptCapabilities': {'image': False}},
                      'authMethods': [], '_meta': {'agentVersion': '1.0.40', 'availableCommands': []}})
    elif method == 'model/list':
        reply(frame, {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low',
                                'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}], 'models': models})
    elif method == 'session/new':
        session_id = f'grok-{uuid.uuid4()}'
        folders(session_id, params.get('cwd'))
        reply(frame, {'sessionId': session_id, 'models': {'currentModelId': 'fixture', 'availableModels': models}})
    elif method == 'session/load':
        session_id = params.get('sessionId') or session_id
        folders(session_id, params.get('cwd'))
        reply(frame, {'sessionId': session_id, 'models': {'currentModelId': 'fixture', 'availableModels': models}})
    elif method == 'session/prompt':
        text = prompt_text(params.get('prompt'))
        log(text)
        cancelled.clear()
        threading.Thread(target=grok_prompt, args=(frame, text), daemon=True).start()
    elif method == 'session/cancel':
        cancelled.set()
        if 'id' in frame:
            reply(frame, {})
    elif method in ('session/start', 'session/resume'):
        if method == 'session/start':
            session_id = f'muse-{uuid.uuid4()}'
            folders(session_id, params.get('workspaceRoot'))
        else:
            session_id = params.get('sessionId') or session_id
        reply(frame, {'session': {'sessionId': session_id, 'status': 'idle', 'modelId': 'fixture',
                                  'workspaceRoot': folders(session_id), 'approvalMode': {'mode': 'allowAll'}}})
    elif method == 'approval/decide':
        with (HOME / 'muse-approvals.jsonl').open('a') as out:
            out.write(json.dumps({'choiceId': params.get('choiceId')}) + '\n')
        reply(frame, {})
    elif method == 'turn/start':
        text = prompt_text(params.get('input'))
        log(text)
        turn = str(uuid.uuid4())
        cancelled.clear()
        reply(frame, {'turnId': turn, 'status': 'accepted', 'startedNewTurn': True})
        threading.Thread(target=muse_turn, args=(turn, text), daemon=True).start()
    # Muse Code's stop: `turn/interrupt` since 2026-10-11, `turn/cancel` before.
    elif method in ('turn/cancel', 'turn/interrupt'):
        cancelled.set()
        reply(frame, {})
    elif method == '_x.ai/session/info':
        reply(frame, {'context': {'used': 10, 'total': 100, 'freeTokens': 90, 'usagePct': 10}, 'turns': 0})
    elif 'id' in frame:
        reply(frame, {})

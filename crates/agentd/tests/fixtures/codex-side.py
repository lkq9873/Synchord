#!/usr/bin/python3
"""Codex 0.155.1 side-fork ordering measured on 2026-09-26. No model or account.

thread/started can precede the fork reply. Ephemeral threads have separate ids,
normal turn/item notifications, no stored history, and no goal support.
"""
import json
import os
from pathlib import Path
import sys
import uuid

if '--version' in sys.argv:
    print('codex-cli 0.155.1')
    sys.exit(0)

root = Path(os.environ['HOME'])
case = os.environ.get('SIDE_CASE', '')
# What a title is asked of: the cheap pair, unless the case lists the model
# a person chose for it.
title_model, title_effort = ('fixture-title', 'high') if case == 'titles-chosen' else ('gpt-6-luna', 'low')
saved_case = case.startswith('saved')
thread_file = root / 'native-threads.json'
threads = json.loads(thread_file.read_text()) if saved_case and thread_file.exists() else {}
running = {}
sequence = 0


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, result):
    if saved_case:
        thread_file.write_text(json.dumps(threads))
    send({'id': q['id'], 'result': result})


def error(q, message, code=-32600):
    send({'id': q['id'], 'error': {'code': code, 'message': message}})


def note(method, tid, **params):
    send({'method': method, 'params': {'threadId': tid, **params}})


def completed(tid, turn, status='completed'):
    running.pop(tid, None)
    note('turn/completed', tid, turn={'id': turn, 'status': status})


for line in sys.stdin:
    q = json.loads(line)
    with (root / 'calls.jsonl').open('a') as log:
        log.write(json.dumps(q) + '\n')
    if 'method' not in q or 'id' not in q:
        continue
    m = q['method']
    p = q.get('params', {})
    tid = p.get('threadId')
    if m == 'initialize':
        reply(q, {})
    elif m == 'model/list':
        models = [{'model': 'fixture', 'displayName': 'Fixture',
                   'defaultReasoningEffort': 'low', 'isDefault': True,
                   'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]
        if case == 'titles-chosen':
            models.append({'model': 'fixture-title', 'displayName': 'Fixture Title',
                           'defaultReasoningEffort': 'medium',
                           'supportedReasoningEfforts': [{'reasoningEffort': 'medium'}, {'reasoningEffort': 'high'}]})
        reply(q, {'data': models})
    elif m == 'thread/start':
        tid = str(uuid.uuid4()) if saved_case else 'parent-' + str(len(threads))
        threads[tid] = {'id': tid, 'ephemeral': bool(p.get('ephemeral'))}
        if saved_case:
            threads[tid].update({'historyMode':'paginated','path':str(root / (tid + '.jsonl'))})
        if p.get('ephemeral'):
            assert p['model'] == title_model and p['allowProviderModelFallback'] is False
            assert p['config']['model_reasoning_effort'] == title_effort
            assert p['sandbox'] == 'read-only' and p['dynamicTools'] == []
        reply(q, {'thread': threads[tid]})
    elif m == 'thread/fork':
        if case == 'no-rollout':
            error(q, 'no rollout found for thread id ' + tid)
            continue
        if case == 'unsupported':
            error(q, 'ephemeral fork unavailable')
            continue
        assert p['excludeTurns'] is True
        saved = bool(p.get('attachToSource'))
        assert p['ephemeral'] is (not saved)
        if saved_case and case == 'saved-unsupported' and saved:
            error(q, 'attached threads is not supported yet')
            continue
        assert not p.get('deferGoalContinuation'), 'real CLI refuses this combination'
        assert 'reference context' in p['developerInstructions']
        child = tid if case == 'same-id' else str(uuid.uuid4()) if saved_case else 'side-' + str(len(threads))
        thread = {'id': child, 'forkedFromId': tid, 'parentThreadId': None,
                  'ephemeral': (not saved) if saved_case else case != 'persistent', 'path': None, 'turns': []}
        if saved:
            thread.update({'attachedToThreadId':tid,'historyMode':'paginated','path':str(root/(child+'.jsonl'))})
        if case == 'saved-wrong-attach': thread['attachedToThreadId'] = 'foreign'
        if case == 'saved-early-warning':
            note('thread/backgroundTerminals/closed',child,processId='early',reason='completed')
        if case == 'wrong-parent':
            thread['forkedFromId'] = 'unrelated-thread'
        if child != tid:
            threads[child] = thread
            send({'method': 'thread/started', 'params': {'thread': thread}})
        policy = {'approvalPolicy': p.get('approvalPolicy', 'on-request'),
                  'approvalsReviewer': p.get('approvalsReviewer', 'user'),
                  'sandbox': {'type': 'dangerFullAccess' if p.get('sandbox') == 'danger-full-access'
                              else 'workspaceWrite', 'writableRoots': [], 'networkAccess': False}}
        reply(q, {'thread': thread, 'model': 'fixture', 'reasoningEffort': 'low',
                  **({} if case == 'missing-policy' else policy)})
    elif m == 'thread/read':
        reply(q, {'thread': threads.get(tid, {'id': tid})})
    elif m == 'thread/resume':
        tid = p.get('threadId') or p.get('id')
        if tid not in threads:
            error(q,'thread not found')
        else:
            thread = dict(threads[tid])
            if case == 'saved-wrong-resume' and thread.get('attachedToThreadId'): thread['attachedToThreadId'] = 'foreign'
            if thread.get('attachedToThreadId'):
                assert p['config']['features.multi_agent'] is False
                assert 'reference context' in p['developerInstructions']
            reply(q,{'thread':thread,'model':'fixture','reasoningEffort':'low','approvalPolicy':'on-request','approvalsReviewer':'user','sandbox':{'type':'workspaceWrite','writableRoots':[],'networkAccess':False}})
    elif m == 'thread/inject_items':
        assert len(p['items']) == 2
        assert p['items'][0]['role'] == 'developer'
        assert '<side_conversation>' in p['items'][0]['content'][0]['text']
        if case == 'saved-no-inject':
            error(q, 'Method not found', -32601)
            continue
        threads[tid]['boundary'] = True
        reply(q,{})
    elif m == 'thread/list':
        if case == 'saved-list-error': error(q,'synthetic attached list unavailable')
        elif case == 'saved-list-malformed': reply(q,{'data':[{'id':'foreign','attachedToThreadId':'wrong'}],'nextCursor':None})
        else: reply(q,{'data':[t for t in threads.values() if t.get('attachedToThreadId') == p.get('attachedToThreadId')],'nextCursor':None})
    elif m == 'thread/delete':
        if (root/'writer-held').exists(): error(q,'active writer is held by another client')
        elif tid not in threads: error(q, 'thread not found: ' + tid)
        elif any(t.get('attachedToThreadId') == tid for t in threads.values()): error(q,'attached threads must be deleted first')
        else:
            threads.pop(tid,None)
            reply(q,{})
    elif m == 'thread/goal/get':
        if threads[tid]['ephemeral']:
            error(q, 'ephemeral thread does not support goals')
        else:
            reply(q, {'goal': None})
    elif m in ['turn/start', 'review/start']:
        if 'outputSchema' in p:
            assert p['effort'] == title_effort and p['model'] == title_model
            turn='title-turn'
            reply(q, {'turn': {'id':turn}})
            note('item/completed', tid, turnId=turn,item={'type':'agentMessage','id':'title','text':json.dumps({'title':'Repair parser boundaries'})})
            completed(tid,turn)
            continue
        if (case == 'turn-error' and threads[tid]['ephemeral']) or (case == 'saved-turn-error' and threads[tid].get('attachedToThreadId')):
            error(q, 'side turn refused')
            continue
        if threads[tid].get('attachedToThreadId'):
            assert threads[tid].get('boundary'), 'saved boundary must persist before first prompt'
        sequence += 1
        turn = 'turn-' + str(sequence)
        running[tid] = turn
        note('turn/started', tid, turn={'id': turn, 'status': 'inProgress'})
        reply(q, {'turn': {'id': turn}})
        text = p.get('input', [{}])[0].get('text', 'review')
        if text == 'crash':
            sys.exit(7)
        if text == 'approval':
            item = 'approve-' + turn
            note('item/started', tid, turnId=turn,
                 item={'id': item, 'type': 'commandExecution', 'command': 'synthetic check',
                       'cwd': str(root), 'status': 'inProgress'})
            send({'id': 'permission-' + turn, 'method': 'item/commandExecution/requestApproval',
                  'params': {'threadId': tid, 'turnId': turn, 'itemId': item,
                             'command': 'synthetic check', 'cwd': str(root),
                             'reason': 'Synthetic side approval'}})
        elif text == 'bounded replay':
            for i in range(600):
                note('item/agentMessage/delta', tid, turnId=turn, itemId='msg-' + turn,
                     delta='chunk-' + str(i) + '\n')
            completed(tid, turn)
        elif not text.startswith('hold') and m != 'review/start':
            note('item/agentMessage/delta', tid, turnId=turn, itemId='msg-' + turn,
                 delta='answer:' + text)
            completed(tid, turn)
    elif m == 'turn/interrupt':
        reply(q, {})
        if running.get(tid) == p['turnId']:
            completed(tid, p['turnId'], 'interrupted')
    elif m == 'thread/backgroundTerminals/list':
        reply(q, {'data': []})
    elif m == 'thread/unsubscribe':
        reply(q, {'status': 'unsubscribed'})
        note('thread/closed', tid)
    else:
        reply(q, {})

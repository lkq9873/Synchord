#!/usr/bin/python3
"""A `muse serve` stand-in that goes back to before a message as Muse Code
1.4.25 does (measured on its echo provider): `session/rewind`
publishes a child session that ends before the message and leaves its source
as it was; the child names the messages it was given anew, in the same
order, and keeps the earlier turns' ids for its last turn alone, so
`session/fork` refuses a cut at any other turn it was given; a session that
has had a goal is blocked throughout; a name given to a session is not its
branch's. Sessions are kept in one file, so every host sees them.

Files beside the home's: `no-rewind` (a host without the methods),
`refuse-branch` (a published branch does not open) and `calls.jsonl`, every
request with its process."""
import json
import os
import sys
import uuid

home = os.environ['HOME']
store = os.path.join(home, 'muse-sessions.json')

# Synchord asks for a conversation's title in a host of its own.
if '--no-session-log' in sys.argv:
    sys.exit(0)
if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.25 (1.4.25-R9361.1)')
    sys.exit(0)


def flag(name):
    return os.path.exists(os.path.join(home, name))


def load():
    try:
        with open(store) as f:
            return json.load(f)
    except FileNotFoundError:
        return {}


def save(sessions):
    with open(store + f'.{os.getpid()}', 'w') as f:
        json.dump(sessions, f)
    os.replace(store + f'.{os.getpid()}', store)


def send(value):
    print(json.dumps(value), flush=True)


def reply(q, data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})


def refuse(q, code, kind, **data):
    send({'jsonrpc': '2.0', 'id': q['id'], 'error': {'code': code, 'message': kind, 'data': dict(data, kind=kind)}})


def loaded_elsewhere(session):
    """A session is loaded in one live host at a time."""
    lease = os.path.join(home, f'lease-{session}')
    if os.path.exists(lease):
        with open(lease) as f:
            holder = int(f.read())
        if holder != os.getpid():
            try:
                os.kill(holder, 0)
                return True
            except OSError:
                pass
    with open(lease, 'w') as f:
        f.write(str(os.getpid()))
    return False


def described(name, kept):
    last = kept['units'][-1]['turn'] if kept['units'] else None
    return {
        'sessionId': name, 'status': 'idle', 'turnCount': len(kept['units']), 'path': f'/sessions/{name}',
        'createdAt': '2026-11-30T00:00:00Z', 'updatedAt': '2026-11-30T00:00:00Z', 'activeTurnId': None,
        'forkedFrom': kept['from'], 'modelId': 'fixture', 'providerId': 'echo', 'workspaceRoot': kept['workspace'],
        'name': kept['name'], 'nameOrigin': kept['origin'], 'approvalMode': {'mode': 'allowAll'},
        'permissionState': {'profileId': None}, 'lastTurn': last}


def branch(sessions, source, upto, name, rewind):
    kept = sessions[source]
    sessions[name] = {
        # Named anew, in order; each keeps the turn it was.
        'units': [{'id': str(uuid.uuid4()), 'turn': u['turn'], 'words': u['words'], 'ended': u['ended'], 'given': True}
                  for u in kept['units'][:upto]],
        'workspace': kept['workspace'], 'name': f'automatic-{name[:8]}', 'origin': 'automatic', 'goal': kept['goal'],
        'from': {'sessionId': source, 'isRewind': rewind}, 'branch': rewind}


instances = {}
attempts = {}
running = {}

for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params') or {}
    with open(os.path.join(home, 'calls.jsonl'), 'a') as f:
        f.write(json.dumps({'pid': os.getpid(), 'method': m, 'params': p}) + '\n')
    if 'id' not in q:
        continue
    sessions = load()
    session = p.get('sessionId')
    kept = sessions.get(session)
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'version': '1.4.25'}, 'grantedCapabilities': ['userShell']})
    elif m == 'session/start':
        session = str(uuid.uuid4())
        loaded_elsewhere(session)
        instances[session] = str(uuid.uuid4())
        sessions[session] = {'units': [], 'workspace': p['workspaceRoot'], 'name': 'automatic-name', 'origin': 'automatic',
                             'goal': False, 'from': None, 'branch': False}
        save(sessions)
        reply(q, {'session': described(session, sessions[session])})
    elif m == 'session/resume':
        if kept is None:
            refuse(q, -32020, 'sessionNotFound')
        elif loaded_elsewhere(session):
            refuse(q, -32021, 'sessionInUse')
        elif kept['branch'] and flag('refuse-branch'):
            refuse(q, -32000, 'the branch cannot be loaded')
        else:
            instances[session] = str(uuid.uuid4())
            reply(q, {'session': described(session, kept), 'pendingRequests': []})
    elif m == 'session/read' and kept is not None:
        reply(q, {'session': described(session, kept), 'pendingRequests': []})
    elif m == 'session/list':
        reply(q, {'nextCursor': None, 'sessions': [described(name, each) for name, each in sessions.items()]})
    elif m == 'session/rename':
        kept.update(name=p['name'].lower(), origin='custom')
        save(sessions)
        reply(q, {'commandId': p['commandId'], 'status': 'accepted', 'name': kept['name']})
    elif m == 'model/list':
        reply(q, {'models': [{'modelId': 'fixture'}]})
    elif m == 'turn/start':
        words = next((part['text'] for part in p['input'] if part.get('type') == 'text'), '')
        turn = p['commandId']
        kept['units'].append({'id': turn, 'turn': turn, 'words': p.get('displayText', words), 'ended': 'completed', 'given': False})
        save(sessions)
        reply(q, {'turnId': turn, 'disposition': 'started', 'status': 'accepted'})
        if words == 'hold':
            running[session] = turn
        else:
            send({'jsonrpc': '2.0', 'method': 'turn/completed',
                  'params': {'sessionId': session, 'turnId': turn, 'terminal': 'completed'}})
    elif m == 'session/userShell':
        # Run beside the messages: no point to go back to.
        reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
        send({'jsonrpc': '2.0', 'method': 'item/completed', 'params': {'sessionId': session, 'item': {
            'itemId': f"shell-{p['commandId']}", 'kind': 'userShell', 'turnId': None, 'commandId': p['commandId'],
            'commandText': p['commandText'], 'status': 'completed', 'visibleOutput': 'printed'}}})
    elif m == 'turn/interrupt':
        turn = running.pop(session, None)
        reply(q, {'status': 'accepted'})
        if turn:
            kept['units'][-1]['ended'] = 'cancelled'
            save(sessions)
            send({'jsonrpc': '2.0', 'method': 'turn/completed',
                  'params': {'sessionId': session, 'turnId': turn, 'terminal': 'cancelled'}})
    elif m.startswith('session/rewind') and flag('no-rewind'):
        refuse(q, -32601, 'methodNotFound')
    elif m == 'session/rewindRead':
        attempt = attempts.get(p.get('attemptId'))
        if attempt:
            # Admitted, then published.
            attempt['publicationState'] = 'published' if attempt.pop('seen', False) else 'pending'
            attempt['seen'] = attempt['publicationState'] == 'pending'
        reply(q, {'sessionId': session, 'sourceInstanceId': instances.get(session), 'automaticContinuation': 'enabled',
                  'backgroundWork': None, 'attempt': attempt,
                  'rewindAvailability': {'state': 'available' if kept and kept['units'] else 'empty'}})
    elif m == 'session/rewindPoints':
        # Newest first, two to a page.
        newest = list(reversed(kept['units']))
        at = int(p.get('cursor') or 0)
        page = newest[at:at + 2]
        reply(q, {'sessionId': session, 'sourceInstanceId': instances[session], 'olderHistoryUnavailable': False,
                  'emptyReason': None if newest else 'notRewindUnit',
                  'nextCursor': str(at + 2) if at + 2 < len(newest) else None,
                  'candidates': [{'unitId': u['id'], 'displayText': u['words'], 'selection': f"rs1.{u['id']}",
                                  'capability': 'blocked' if kept['goal'] else 'exact',
                                  'losses': [{'count': 1, 'reason': 'goalHistoryPresent'}] if kept['goal'] else []}
                                 for u in page]})
    elif m == 'session/rewind':
        at = next((i for i, u in enumerate(kept['units']) if p.get('selection') == f"rs1.{u['id']}"), None)
        if p['sourceInstanceId'] != instances[session]:
            refuse(q, -32030, 'commandRejected', reason='rewind_source_changed')
        elif kept['goal'] or at is None:
            refuse(q, -32030, 'commandRejected', reason='rewind_selection_blocked')
        else:
            branch(sessions, session, at, p['childSessionId'], True)
            save(sessions)
            attempts[p['commandId']] = {'commandId': p['commandId'], 'childSessionId': p['childSessionId'],
                                        'phase': 'ready', 'publicationState': 'pending', 'error': None}
            reply(q, {'commandId': p['commandId'], 'status': 'accepted'})
    elif m == 'session/fork':
        cut = (p.get('cutPoint') or {}).get('lastTurnId')
        units = kept['units']
        given = [u for u in units if u['given']]
        at = next((i for i, u in enumerate(units) if u['turn'] == cut
                   and ((not u['given'] and u['ended'] == 'completed') or (u['given'] and u is given[-1]))), None)
        if cut is not None and at is None:
            refuse(q, -32023, 'forkBoundaryInvalid')
        else:
            name = str(uuid.uuid4())
            branch(sessions, session, len(units) if cut is None else at + 1, name, False)
            loaded_elsewhere(name)
            save(sessions)
            reply(q, {'session': {'sessionId': name}})
    else:
        reply(q, {})

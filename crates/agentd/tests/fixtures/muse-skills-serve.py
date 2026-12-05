#!/usr/bin/python3
"""A `muse` stand-in that serves sessions and lists skills, for the
`skill/setActivation` switch: `serve` speaks enough MSP to hold a live
conversation (`initialize`, `session/start`, `model/list`,
`skill/setActivation`), and the `skills` commands list and switch two
fixture skills with the same state. Shapes as Muse Code 1.4.4 answered
on 2026-10-11. Runs no model."""
import json
import os
from pathlib import Path
import sys
import threading
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)

root = Path(os.environ['HOME'])
args = sys.argv[1:]
state_path = root / 'muse-skill-msp.json'
native = 'muse-skill-session'
out = threading.Lock()


def state():
    if state_path.exists():
        return json.loads(state_path.read_text())
    return {'uskill': 'on', 'house-style': 'on'}


def remember(key, value):
    data = state()
    data[key] = value
    state_path.write_text(json.dumps(data))


def log(value):
    with (root / 'calls.jsonl').open('a') as file:
        file.write(json.dumps({'agent': 'muse', **value}) + '\n')


def send(value):
    with out:
        print(json.dumps(value), flush=True)


if '--version' in args:
    print('1.4.4-fixture')
    sys.exit(0)

if args[:2] == ['skills', 'list']:
    kept = state()
    send({'diagnostics': [], 'skills': [
        {'name': 'uskill', 'id': 'uskill', 'description': 'The person\u2019s own skill',
         'scope': 'user', 'path': str(root / 'uskill' / 'SKILL.md'), 'activation': kept['uskill']},
        {'name': 'house-style', 'id': 'house-style', 'description': "The project's own skill",
         'scope': 'project', 'path': '.agents/skills/house-style/SKILL.md',
         'activation': kept['house-style']},
    ]})
    sys.exit(0)

if args[:1] == ['skills'] and len(args) > 2 and args[1] in ('enable', 'disable', 'user-only'):
    switched = {'enable': 'on', 'disable': 'off', 'user-only': 'user-invocable-only'}[args[1]]
    logged = {'mutation': 'skill-shell', 'id': args[2]}
    if args[1] == 'user-only':
        logged['activation'] = switched
    else:
        logged['enabled'] = args[1] == 'enable'
    log(logged)
    remember(args[2], switched)
    send({'activation': switched, 'scope': 'user', 'selector': args[2],
          'settings_path': '$CONFIG_DIR/settings.json'})
    sys.exit(0)

if args[:1] != ['serve']:
    print('fixture takes serve or skills', file=sys.stderr)
    sys.exit(2)

for line in sys.stdin:
    q = json.loads(line)
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    log({'serve': m, 'params': p})
    if m == 'initialize':
        send({'jsonrpc': '2.0', 'id': q['id'],
              'result': {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.4-fixture'}}})
    elif m == 'initialized':
        pass
    elif m == 'session/start':
        send({'jsonrpc': '2.0', 'id': q['id'],
              'result': {'session': {'sessionId': native, 'modelId': 'fixture', 'providerId': 'meta',
                                     'approvalMode': {'mode': 'promptUnmatched'}},
                         'viewCursor': ''}})
    elif m == 'model/list':
        send({'jsonrpc': '2.0', 'id': q['id'], 'result': {'models': [{'modelId': 'fixture'}]}})
    elif m == 'skill/setActivation':
        kept = state()
        scope = p.get('scope')
        selector = p.get('selector')
        previous = kept.get(selector, 'on')
        switched = p.get('activation', 'off')
        # As on the host: the middle state lands in the settings under the
        # CLI's spelling, whatever the call spelled it.
        remember(selector, {'userInvocableOnly': 'user-invocable-only'}.get(switched, switched))
        send({'jsonrpc': '2.0', 'id': q['id'],
              'result': {'activation': switched, 'previous': previous, 'scope': scope,
                         'selector': selector, 'status': 'accepted',
                         'commandId': p.get('commandId')}})
    elif 'id' in q:
        send({'jsonrpc': '2.0', 'id': q['id'],
              'result': {'commandId': p.get('commandId'), 'status': 'accepted'}})

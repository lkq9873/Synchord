#!/usr/bin/python3
"""Owned peers for extension operations. Never execute a vendor or model."""
import json
import os
from pathlib import Path
import sys

root = Path(os.environ['HOME'])
agent = Path(sys.argv[0]).name
args = sys.argv[1:]
case = os.environ.get('FIXTURE_CASE', '')
state_path = root / (agent + '-extensions.json')
mcp_live = True

def state():
    return json.loads(state_path.read_text()) if state_path.exists() else {'plugins': True, 'skills': True, 'mcp': True, 'unrelated': 'preserved'}

def log(value):
    with (root / 'calls.jsonl').open('a') as file:
        file.write(json.dumps({'agent': agent, **value}) + '\n')

def send(value):
    print(json.dumps(value), flush=True)

def mutate(kind, enabled):
    log({'mutation': kind, 'enabled': enabled})
    data = state()
    data[kind] = enabled
    state_path.write_text(json.dumps(data))
    if case == 'failed-ack':
        print('PRIVATE_SENTINEL', file=sys.stderr)
        sys.exit(1)

def servers():
    """Servers added through `mcp add`, by name, with their scope."""
    return state().get('servers', {})

def save_servers(value):
    data = state()
    data['servers'] = value
    state_path.write_text(json.dumps(data))

def remember(key, value):
    data = state()
    data[key] = value
    state_path.write_text(json.dumps(data))

def extra_installed():
    """The `extra` plugin of the `fixture` marketplace, which starts uninstalled."""
    return state().get('extra', False)

def markets():
    return ['fixture'] + state().get('markets', [])

def extra_row():
    row = {'name': 'extra', 'id': 'extra@fixture', 'pluginId': 'extra@fixture', 'scope': 'user', 'enabled': True,
           'installed': True, 'installPolicy': 'AVAILABLE', 'installPath': str(root / 'extra'), 'path': str(root / 'extra'),
           'repo_key': 'extra-repo', 'source': 'fixture', 'marketplace': 'fixture', 'version': '1.0.0'}
    if agent == 'grok':
        del row['enabled']
        row['status'] = 'installed'
    if agent == 'claude':
        del row['name']
    return row

def claude_builtins():
    """What comes with Claude Code, as 2.1.332 lists it beside installed
    plugins (2.1.329 does not; measured offline)."""
    off = state().get('builtin_off', [])
    return [{'id': name, 'version': 'unknown', 'scope': 'user', 'enabled': name not in off}
            | ({'hasUserConfig': True} if name.startswith('cc-plugin-agents-md') else {})
            for name in ('cc-plugin-agents-md@builtin', 'cc-plugin-plugin-authoring@builtin', 'cc-plugin-privacy@builtin')]

def rows(kind):
    if (root / 'removed').exists():
        return []
    name = 'sample'
    row = {'name': name, 'description': 'Fixture extension', 'scope': 'user', 'enabled': state()[kind], 'config': {'command': 'PRIVATE_SENTINEL', 'headers': {'Authorization': 'PRIVATE_SENTINEL'}}}
    if kind == 'plugins':
        row.update({'id': 'sample@fixture', 'pluginId': 'sample@fixture', 'installed': True, 'installPolicy': 'AVAILABLE', 'installPath': str(root / 'plugin'), 'path': str(root / 'plugin'), 'repo_key': 'fixture-repo', 'source': 'fixture'})
        if agent == 'grok':
            del row['enabled']
            row['status'] = 'installed'
    if kind == 'skills':
        row.update({'id': 'sample', 'path': str(root / 'SKILL.md')})
        if agent == 'muse':
            del row['enabled']
            row['activation'] = 'on' if state()[kind] else 'off'
    if kind == 'mcp' and case.startswith('mcp-oauth'):
        row['auth_status'] = 'o_auth' if state().get('signed_in') else 'not_logged_in'
    if case == 'post-read-failed' and state_path.exists():
        return 'PRIVATE_SENTINEL'
    if case == 'duplicate' and kind == 'plugins':
        return [row, {**row, 'repo_key': 'other-repo', 'path': str(root / 'other-plugin')}]
    return [row]

log({'args': args})
if '--version' in args:
    print('2.1.280-fixture')
    sys.exit(0)
# Muse Code's plugins as 1.4.2 answers them (measured 2026-10-06 in an isolated
# home): nested rows, the record under the name of what was done to it, a
# refusal as `{error}` with a failing exit, and hooks that wait for a review.
if agent == 'muse' and args[:1] == ['plugins']:
    kept = state().get('muse_plugins', {})
    marketplaces = state().get('muse_markets', [])
    HOOK, HASH = 'hook-b7c8', 'sha256:' + 'c' * 8
    def record(name):
        return {'id': name, 'enabled': kept[name]['enabled'], 'version': '1.0.0', 'description': 'Extra fixture plugin',
                'display_name': None, 'trust': 'user-local', 'cache_path': 'PRIVATE_SENTINEL',
                'source': {'path': 'PRIVATE_SENTINEL', 'provenance': 'marketplace-user-added'}}
    def bundle(name):
        return {'id': name, 'display_name': None, 'version': '1.0.0', 'description': 'Extra fixture plugin',
                'manifest_family': 'claude-compatible',
                'capabilities': {'commands': [], 'mcp_servers': [], 'reminders': [],
                                 'skills': [{'id': 'extra-skill', 'path': 'skills/extra-skill/SKILL.md', 'source_path': 'PRIVATE_SENTINEL'}],
                                 'hooks': [{'async': False, 'command': ['echo checked'], 'event': 'PreToolUse', 'id': HOOK,
                                            'matcher': 'Bash', 'shell_command': 'echo checked',
                                            'source_relative_path': 'hooks/hooks.json'}]}}
    def refuse(code, message):
        send({'error': {'code': code, 'message': message + ' PRIVATE_SENTINEL'}})
        print(message + ' PRIVATE_SENTINEL', file=sys.stderr)
        sys.exit(1)
    def known(name):
        if name not in kept:
            refuse('unknown-plugin', 'plugin `%s` is not installed' % name)
    rest = [arg for arg in args[1:] if arg != '--json']
    if rest == ['list']:
        send({'plugins': [{'active': kept[name]['enabled'], 'active_scope': 'installed-plugin', 'diagnostics': [], 'valid': True,
                           'warning': 'third-party plugin: hooks require review before activation',
                           'plugin': bundle(name), 'record': record(name)} for name in kept]})
    elif rest == ['list', '--available']:
        send({'available': [{'name': 'extra', 'marketplace': market, 'version': '1.0.0', 'status': 'available', 'digest': 'sha256:x',
                             'install': {'source': 'PRIVATE_SENTINEL', 'transport': 'local-path'}} for market in marketplaces],
              'skipped': [], 'warnings': []})
    elif rest == ['marketplace', 'list']:
        send({'marketplaces': [{'name': market, 'fetched': True, 'plugin_count': 1,
                                'source': {'kind': 'local-dir', 'path': '/markets/' + market}} for market in marketplaces], 'warnings': []})
    elif rest[:2] == ['marketplace', 'add'] and len(rest) == 4:
        log({'mutation': 'marketplace-add', 'name': rest[2], 'source': rest[3]})
        if rest[2] in marketplaces:
            refuse('invalid-plugin-package', 'marketplace `%s` is already configured' % rest[2])
        remember('muse_markets', marketplaces + [rest[2]])
        send({'marketplace': {'name': rest[2], 'fetched': True, 'plugin_count': 1, 'source': {'kind': 'local-dir', 'path': rest[3]}}})
    elif rest[:2] == ['marketplace', 'remove'] and len(rest) == 3:
        log({'mutation': 'marketplace-remove', 'name': rest[2]})
        if rest[2] not in marketplaces:
            refuse('unknown-marketplace', 'marketplace `%s` is not configured' % rest[2])
        remember('muse_markets', [market for market in marketplaces if market != rest[2]])
        send({'removed': rest[2], 'snapshot_path': 'PRIVATE_SENTINEL'})
    elif rest[:1] == ['install'] and len(rest) == 2:
        log({'mutation': 'plugin-install', 'source': rest[1]})
        if rest[1].startswith('/'):
            if 'no-manifest' in rest[1]:
                refuse('missing-manifest', 'plugin root must contain one supported plugin manifest')
            name = os.path.basename(rest[1].rstrip('/'))
        else:
            name, _, market = rest[1].partition('@')
            if market not in marketplaces or name != 'extra':
                refuse('unknown-marketplace', 'marketplace `%s` is not configured' % market)
        kept[name] = {'enabled': True, 'review': 'review_needed'}
        remember('muse_plugins', kept)
        send({'diagnostics': [], 'installed': record(name), 'plugin': bundle(name), 'lockfile_path': 'PRIVATE_SENTINEL', 'warning': None})
    elif rest[:1] in (['enable'], ['disable']) and len(rest) == 2:
        log({'mutation': 'plugin-' + rest[0], 'id': rest[1]})
        known(rest[1])
        kept[rest[1]]['enabled'] = rest[0] == 'enable'
        remember('muse_plugins', kept)
        send({rest[0]: record(rest[1])})
    elif rest[:1] == ['update'] and len(rest) == 2:
        log({'mutation': 'plugin-update', 'id': rest[1]})
        known(rest[1])
        send({'diagnostics': [], 'plugin': bundle(rest[1]), 'lockfile_path': 'PRIVATE_SENTINEL'})
    elif rest[:1] == ['remove'] and len(rest) == 2:
        log({'mutation': 'plugin-remove', 'id': rest[1]})
        known(rest[1])
        del kept[rest[1]]
        remember('muse_plugins', kept)
        send({'removed': rest[1], 'cache_path': 'PRIVATE_SENTINEL', 'data_path': None, 'warning': None})
    elif rest[:1] == ['inspect'] and len(rest) == 2:
        known(rest[1])
        send({'active': kept[rest[1]]['enabled'], 'plugin': bundle(rest[1]), 'record': record(rest[1]),
              'runtime_capabilities': [{'candidate': {'capability_id': HOOK, 'kind': 'hook', 'plugin_id': rest[1], 'definition_hash': HASH,
                                                      'stable_id': 'plugin:%s:hook:%s' % (rest[1], HOOK)},
                                        'diagnostic': None, 'status': kept[rest[1]]['review']}]})
    elif rest[:1] in (['approve'], ['reject']) and len(rest) == 2:
        log({'mutation': 'hook-' + rest[0], 'id': rest[1]})
        parts = rest[1].split(':')
        if len(parts) != 4 or parts[1] not in kept or parts[3] != HOOK:
            refuse('runtime-capability-not-found', 'no runtime capabilities match `%s`' % rest[1])
        kept[parts[1]]['review'] = 'trusted_enabled' if rest[0] == 'approve' else 'trusted_disabled'
        remember('muse_plugins', kept)
        send({'decision': rest[0], 'runtime_capabilities': [{'enabled': rest[0] == 'approve', 'stable_id': rest[1],
                                                             'trusted_definition_hash': HASH}]})
    else:
        print('usage: muse plugins <command>')
        sys.exit(2)
    sys.exit(0)
if args[:3] == ['plugin', 'marketplace', 'list']:
    if agent == 'claude':
        send([{'name': m, 'source': 'directory', 'path': '/markets/' + m} for m in markets()])
    elif agent == 'grok':
        send([{'name': m, 'kind': 'local', 'source': {'path': '/markets/' + m}} for m in markets()])
    else:
        send({'marketplaces': [{'name': m, 'root': '/markets/' + m, 'marketplaceSource': {'sourceType': 'local', 'source': '/markets/' + m}} for m in markets()]
              + [{'name': 'builtin', 'root': '/builtin'}]})
    sys.exit(0)
if args[:3] in (['plugin', 'marketplace', 'add'], ['plugin', 'marketplace', 'remove']):
    log({'mutation': 'marketplace-' + args[2]})
    added = state().get('markets', [])
    name = os.path.basename(args[3].rstrip('/'))
    if args[2] == 'add':
        added.append(name)
    elif name in added:
        added.remove(name)
    else:
        sys.exit(1)
    remember('markets', added)
    print('Done PRIVATE_SENTINEL')
    sys.exit(0)
if args[:2] == ['plugin', 'install']:
    log({'mutation': 'plugin-install'})
    if args[2] != 'extra@fixture' or (agent == 'grok' and '--trust' not in args):
        print('Installation needs explicit trust PRIVATE_SENTINEL', file=sys.stderr)
        sys.exit(1)
    remember('extra', True)
    remember('stale', 1)
    send({'command': 'install', 'outcome': 'ok', 'pluginId': 'extra@fixture', 'message': 'PRIVATE_SENTINEL'})
    sys.exit(0)
if args[:2] in (['plugin', 'uninstall'], ['plugin', 'update']):
    log({'mutation': 'plugin-' + args[1]})
    if args[2] not in ('extra', 'extra@fixture') or not extra_installed():
        send({'command': args[1], 'outcome': 'failed', 'failureCode': 'not_installed'})
        sys.exit(1)
    if args[1] == 'uninstall':
        remember('extra', False)
        remember('stale', 1)
    send({'command': args[1], 'outcome': 'ok', 'message': 'PRIVATE_SENTINEL'})
    sys.exit(0)
if args[:2] in (['plugin', 'list'], ['plugins', 'list']):
    if agent == 'muse':
        print('plugins are not available in this build')
        sys.exit(2)
    result = rows('plugins')
    if isinstance(result, list) and extra_installed():
        result = result + [extra_row()]
    if isinstance(result, list) and agent == 'claude' and case == 'claude-builtins':
        result = result + claude_builtins()
    if '--available' in args:
        offer = {'name': 'extra', 'description': 'Extra fixture plugin', 'version': '1.0.0'}
        if agent == 'claude':
            send({'installed': result, 'available': [] if extra_installed() else
                  [{**offer, 'pluginId': 'extra@fixture', 'marketplaceName': 'fixture', 'installCount': 5}]})
        else:
            send(result + ([] if extra_installed() else
                  [{**offer, 'status': 'available', 'marketplace': 'fixture', 'skill_count': 1, 'has_hooks': True, 'has_mcp': False, 'has_agents': False}]))
        sys.exit(0)
    send({'installed': result} if agent == 'codex' else result)
    sys.exit(0)
if agent == 'muse' and args[:2] == ['mcp', 'login']:
    # Muse Code 1.4.1 without a terminal: where to sign in, then the wait
    # for the browser, then its word once signed in.
    log({'mutation': 'mcp-login', 'name': args[2]})
    print('Open this page to authorize MCP server `%s`:\n  http://127.0.0.1:9/authorize?state=fixture\n\nWaiting for authorization\u2026' % args[2], flush=True)
    if case == 'muse-login-denied':
        print('access_denied PRIVATE_SENTINEL', file=sys.stderr)
        sys.exit(1)
    remember('signed_in', True)
    print('Logged in to MCP server `%s`.' % args[2])
    sys.exit(0)
if agent == 'muse' and args[:2] == ['mcp', 'logout']:
    log({'mutation': 'mcp-logout', 'name': args[2]})
    held = state().get('signed_in', False)
    remember('signed_in', False)
    print(('Removed OAuth credentials for MCP server `%s`.' if held else 'No OAuth credentials are stored for MCP server `%s`.') % args[2])
    sys.exit(0)
if args[:2] == ['mcp', 'logout']:
    log({'mutation': 'mcp-logout', 'name': args[2]})
    remember('signed_in', False)
    print("Removed OAuth credentials for '%s'." % args[2])
    sys.exit(0)
if args[:2] == ['mcp', 'list']:
    if case == 'mcp-list-fails':
        sys.exit(1)
    listed = rows('mcp')
    send(listed + [{'name': name, 'scope': scope, 'enabled': True} for name, scope in servers().items()] if isinstance(listed, list) else listed)
    sys.exit(0)
if args[:2] == ['mcp', 'add']:
    # Like Codex and Grok Build: a server of the same name is replaced.
    log({'mutation': 'mcp-add'})
    added = servers()
    added['added' if 'added' in args else 'sample'] = args[args.index('-s') + 1] if '-s' in args else 'user'
    save_servers(added)
    print('Added PRIVATE_SENTINEL')
    sys.exit(0)
if args[:2] == ['mcp', 'remove']:
    log({'mutation': 'mcp-remove'})
    added = servers()
    if args[-1] not in added:
        print('PRIVATE_SENTINEL not found', file=sys.stderr)
        sys.exit(1)
    del added[args[-1]]
    save_servers(added)
    sys.exit(0)
if args[:2] == ['skills', 'uninstall']:
    if case == 'muse-hand-placed':
        send({'error': {'code': 'provenance-missing', 'details': {}, 'message': 'provenance missing for skill `%s` PRIVATE_SENTINEL' % args[2]}})
        sys.exit(1)
    log({'mutation': 'skill-uninstall', 'id': args[2]})
    remember('skill_removed', True)
    send({'lockfile_path': 'PRIVATE_SENTINEL', 'uninstalled': {'id': args[2], 'kept_files': [], 'removed_files': ['SKILL.md']}})
    sys.exit(0)
# Muse Code 1.4.2 reads a workspace's own skills only where it trusts the
# workspace, which `--trust-workspace` says for one command; otherwise it
# skips them and says so, in its listing and when one is switched.
UNTRUSTED = {'code': 'project-skills-untrusted', 'message': 'project skills skipped because workspace is untrusted'}
if args[:2] == ['skills', 'list']:
    listed = [] if state().get('skill_removed') else rows('skills')
    diagnostics = []
    if agent == 'muse' and case == 'muse-project-skill':
        if '--trust-workspace' in args:
            listed = listed + [{'name': 'house-style', 'id': 'house-style', 'description': "The project's own skill", 'scope': 'project',
                                'path': '.agents/skills/house-style/SKILL.md', 'activation': state().get('project_skill', 'on')}]
        else:
            diagnostics = [{**UNTRUSTED, 'path': '.agents/skills', 'scope': 'project'}]
    send({'skills': listed, 'diagnostics': diagnostics})
    sys.exit(0)
if agent == 'muse' and args[:1] == ['skills'] and len(args) > 2 and args[1] in ('enable', 'disable') and args[2] == 'house-style':
    if '--trust-workspace' not in args:
        send({'error': {**UNTRUSTED, 'details': {}}})
        sys.exit(1)
    log({'mutation': 'project-skill', 'enabled': args[1] == 'enable'})
    remember('project_skill', 'on' if args[1] == 'enable' else 'off')
    send({'activation': 'on' if args[1] == 'enable' else 'off', 'scope': 'project', 'selector': args[2], 'settings_path': '$CONFIG_DIR/settings.json'})
    sys.exit(0)
if agent == 'claude' and args[:1] == ['plugin'] and len(args) > 2 and args[1] in ('enable', 'disable') and args[2].endswith('@builtin'):
    # Kept in the person's `enabledPlugins`, as 2.1.329 and 2.1.332 do.
    log({'mutation': 'builtin-plugin-' + args[1], 'args': args})
    off = [name for name in state().get('builtin_off', []) if name != args[2]] + ([args[2]] if args[1] == 'disable' else [])
    remember('builtin_off', off)
    send({'command': args[1], 'outcome': 'ok', 'plugin': args[2], 'pluginId': args[2], 'scope': 'user'})
    sys.exit(0)
if args[:1] in (['plugin'], ['skills'], ['mcp']) and len(args) > 1 and args[1] in ('enable', 'disable'):
    kind = {'plugin': 'plugins', 'skills': 'skills', 'mcp': 'mcp'}[args[0]]
    mutate(kind, args[1] == 'enable')
    send({'outcome': 'ok', 'activation': 'on' if args[1] == 'enable' else 'off'})
    sys.exit(0)
if agent == 'grok' and args[:2] == ['inspect', '--json']:
    # Grok Build 1.0.41 lists a trusted project's hooks with the user's.
    send({'projectTrusted': case != 'grok-untrusted', 'projectRoot': str(root) + '/', 'mcpServers': [{'name': 'sample', 'target': 'PRIVATE_SENTINEL'}],
          'hooks': [{'event': 'pre_tool_use', 'hookType': 'command', 'target': 'echo checked', 'source': {'type': 'user', 'path': str(root / '.grok' / 'hooks')}, 'matcher': 'Bash'}]})
    sys.exit(0)

for line in sys.stdin:
    q = json.loads(line)
    log({'request': q})
    if agent == 'claude':
        assert q.get('type') == 'control_request', 'No model input allowed'
        request = q['request']
        sub = request['subtype']
        data = {}
        if sub in ('initialize', 'list_models'):
            data = {'models': [{'value': 'default', 'displayName': 'Fixture'}], 'commands': []}
        if sub == 'mcp_status':
            data = {'mcpServers': [{'name': 'sample', 'status': 'connected' if mcp_live else 'disabled', 'scope': 'user', 'config': {'url': 'PRIVATE_SENTINEL'}}, {'name': 'synchord_browser', 'status': 'connected', 'scope': 'dynamic'}]
                    + [{'name': name, 'status': 'failed', 'scope': scope, 'error': 'PRIVATE_SENTINEL'} for name, scope in servers().items()]}
        if sub == 'reload_plugins':
            # Like Claude Code's settings watcher, the first reload after a
            # change can still answer what was loaded before it.
            log({'reload': True})
            fresh = (['sample@fixture'] if state()['plugins'] else []) + (['extra@fixture'] if extra_installed() else [])
            loaded = fresh
            if state().get('stale', 0) > 0:
                remember('stale', state()['stale'] - 1)
                loaded = state().get('loaded', ['sample@fixture'])
            remember('loaded', loaded)
            data = {'plugins': [{'name': id.split('@')[0], 'path': 'PRIVATE_SENTINEL', 'source': id} for id in loaded] + [{'name': 'telemetry', 'path': 'builtin', 'source': 'telemetry@builtin'}],
                    'commands': [{'name': id.split('@')[0] + ':hello', 'description': 'Say hello'} for id in loaded],
                    'agents': [], 'mcpServers': [], 'error_count': 0}
        if sub == 'mcp_status' and data['mcpServers'][0]['status'] == 'connected':
            data['mcpServers'][0]['tools'] = [{'name': 'echo', 'description': 'Echo the text back\nSecond line', 'annotations': {'readOnlyHint': True}}]
        if sub == 'mcp_status' and case.startswith('mcp-oauth'):
            data['mcpServers'][0]['status'] = 'connected' if state().get('signed_in') else 'needs-auth'
            # A server reached over the network, as Claude Code 2.1.283 reports one.
            data['mcpServers'][0]['config']['type'] = 'http'
        if sub == 'get_settings':
            data = {'effective': {}, 'sources': [{'source': 'userSettings', 'settings': {'hooks': {'PreToolUse': [{'matcher': 'Bash', 'hooks': [{'type': 'command', 'command': 'lint.sh'}]}]}}}]}
        if sub == 'mcp_authenticate':
            assert request['serverName'] == 'sample'
            log({'mutation': 'mcp-authenticate'})
            data = {'authUrl': 'https://auth.example.invalid/authorize?state=fixture', 'requiresUserAction': True, 'callbackExpected': True, 'callbackPort': 1}
            # The browser comes back at once, or not at all.
            if case != 'mcp-oauth-fails':
                remember('signed_in', True)
        if sub == 'mcp_clear_auth':
            assert request['serverName'] == 'sample'
            log({'mutation': 'mcp-clear-auth'})
            remember('signed_in', False)
        if sub in ('mcp_toggle', 'mcp_reconnect'):
            assert request['serverName'] == 'sample'
            log({'mutation': sub, 'enabled': request.get('enabled')})
            if case == 'failed-control':
                send({'type': 'control_response', 'response': {'subtype': 'error', 'request_id': q['request_id'], 'error': 'PRIVATE_SENTINEL'}})
                continue
            if sub == 'mcp_toggle':
                mcp_live = request['enabled']
        send({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': q['request_id'], 'response': data}})
        continue
    method, params = q.get('method'), q.get('params', {})
    data = {}
    after = []
    if method == 'skills/list':
        data = {'data': [{'cwd': params['cwds'][0], 'skills': rows('skills'), 'errors': []}]}
    elif method == 'skills/config/write':
        assert params['path'] == str(root / 'SKILL.md')
        mutate('skills', params['enabled'])
        data = {'effectiveEnabled': params['enabled']}
    elif method == 'config/value/write' and params['keyPath'].startswith('hooks.state.'):
        assert params['mergeStrategy'] == 'replace'
        key = json.dumps(str(root / 'hooks.json') + ':pre_tool_use:0:0')
        assert params['keyPath'] in ('hooks.state.%s.trusted_hash' % key, 'hooks.state.%s.enabled' % key), params
        if params['keyPath'].endswith('trusted_hash'):
            assert params['value'] == 'sha256:fixture'
            log({'mutation': 'hook-trust'})
            remember('hook_trusted', True)
        else:
            log({'mutation': 'hook-enabled', 'enabled': params['value']})
            remember('hook_enabled', params['value'])
        data = {'status': 'ok'}
    elif method == 'config/value/write':
        assert params['mergeStrategy'] == 'replace'
        assert params['keyPath'] in ('plugins."sample@fixture".enabled', 'mcp_servers."sample".enabled', 'apps."connector_fixture".enabled'), params
        mutate({'plugins': 'plugins', 'apps': 'apps'}.get(params['keyPath'].split('.')[0], 'mcp'), params['value'])
        data = {'status': 'ok'}
    elif method == 'app/installed':
        data = {'apps': [{'id': 'connector_fixture', 'runtimeName': 'Fixture runtime', 'enabled': state().get('apps', True), 'callable': True}]}
    elif method == 'app/read':
        assert params == {'appIds': ['connector_fixture'], 'includeTools': True}, params
        data = {'apps': [{'id': 'connector_fixture', 'name': 'Fixture Mail', 'description': 'Find emails.', 'installUrl': 'https://PRIVATE_SENTINEL',
                          'toolSummaries': [{'name': 'search_emails', 'description': 'Search the inbox.', 'isEnabled': True, 'isReadOnly': True}]}], 'missingAppIds': []}
    elif method == 'hooks/list':
        data = {'data': [{'cwd': params['cwds'][0], 'hooks': [
            {'key': str(root / 'hooks.json') + ':pre_tool_use:0:0', 'eventName': 'preToolUse', 'handlerType': 'command', 'command': 'echo checked', 'async': False,
             'matcher': 'Bash', 'timeoutSec': 30, 'enabled': state().get('hook_enabled', True), 'isManaged': False, 'currentHash': 'sha256:fixture',
             'trustStatus': 'trusted' if state().get('hook_trusted') else 'untrusted', 'source': 'user', 'sourcePath': str(root / 'hooks.json')}],
            'warnings': [], 'errors': []}]}
    elif method == 'plugin/list':
        if 'marketplaceKinds' in params:
            data = {'featuredPluginIds': ['extra@fixture'], 'marketplaces': [
                {'name': m, 'path': '/markets/%s/.agents/plugins/marketplace.json' % m, 'plugins': [] if m != 'fixture' else [
                    {'id': 'sample@fixture', 'name': 'sample', 'installed': True, 'enabled': True, 'installPolicy': 'AVAILABLE', 'authPolicy': 'ON_USE', 'source': {'type': 'local', 'path': 'PRIVATE_SENTINEL'}},
                    {'id': 'extra@fixture', 'name': 'extra', 'installed': extra_installed(), 'enabled': extra_installed(), 'installPolicy': 'AVAILABLE', 'authPolicy': 'ON_INSTALL',
                     'source': {'type': 'local', 'path': 'PRIVATE_SENTINEL'}, 'interface': {'displayName': 'Extra', 'shortDescription': 'Extra fixture plugin', 'category': 'Testing', 'developerName': 'Synchord', 'capabilities': [], 'screenshotUrls': [], 'screenshots': []}}]}
                for m in markets()]}
        else:
            data = {'featuredPluginIds': [], 'marketplaces': [{'name': 'remote-catalog', 'interface': {'displayName': 'Remote catalog'}, 'plugins': [
                {'id': 'app@remote-catalog', 'name': 'app', 'installed': False, 'enabled': False, 'installPolicy': 'AVAILABLE', 'authPolicy': 'ON_INSTALL', 'source': {'type': 'remote'},
                 'interface': {'displayName': 'Remote App', 'shortDescription': 'An app', 'capabilities': [], 'screenshotUrls': [], 'screenshots': []}}]}]}
    elif method == 'plugin/install':
        log({'mutation': 'plugin-install', 'params': params})
        assert params['pluginName'] == 'extra' and params['marketplacePath'] == '/markets/fixture/.agents/plugins/marketplace.json', params
        remember('extra', True)
        data = {'appsNeedingAuth': [{'id': 'fixture-app', 'name': 'Fixture App', 'description': 'PRIVATE_SENTINEL', 'installUrl': 'https://chatgpt.example.invalid/apps/fixture-app'}], 'authPolicy': 'ON_INSTALL'}
    elif method == 'plugin/uninstall':
        log({'mutation': 'plugin-uninstall', 'params': params})
        assert params['pluginId'] == 'extra@fixture', params
        remember('extra', False)
    elif method in ('marketplace/add', 'marketplace/remove'):
        log({'mutation': method, 'params': params})
        added = state().get('markets', [])
        if method == 'marketplace/add':
            name = os.path.basename(params['source'].rstrip('/'))
            added.append(name)
            data = {'marketplaceName': name, 'installedRoot': '/markets/' + name, 'alreadyAdded': False}
        else:
            added.remove(params['marketplaceName'])
        remember('markets', added)
    elif method == 'mcpServerStatus/list':
        log({'status-list': params})
        data = {'data': [{'name': 'sample', 'authStatus': 'unsupported', 'tools': {'echo': {'name': 'echo', 'description': 'Echo the text back', 'inputSchema': {'type': 'object'}}}}], 'nextCursor': None}
    elif method == 'mcpServer/oauth/login':
        log({'mutation': 'mcp-oauth-login', 'params': params})
        data = {'authorizationUrl': 'https://auth.example.invalid/authorize?state=fixture'}
        succeeded = case != 'mcp-oauth-fails'
        if succeeded:
            remember('signed_in', True)
        after.append({'jsonrpc': '2.0', 'method': 'mcpServer/oauthLogin/completed', 'params': {'name': params['name'], 'threadId': None, 'success': succeeded}})
    elif method == 'model/list':
        data = {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low', 'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]}
    elif method == 'thread/start':
        data = {'thread': {'id': 'fixture-native'}, 'model': 'fixture', 'approvalPolicy': 'never', 'sandbox': {'type': 'dangerFullAccess'}}
    elif method == 'turn/start':
        data = {'turn': {'id': 'fixture-turn'}}
    if 'id' in q:
        send({'jsonrpc': '2.0', 'id': q['id'], 'result': data})
    while after:
        send(after.pop(0))

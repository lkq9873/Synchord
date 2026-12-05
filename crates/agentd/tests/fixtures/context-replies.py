# Injected into the existing isolated adapter peers. No vendor/account use.
def context_request(method, params, frame):
    from pathlib import Path
    import os, threading
    home = Path(os.environ['HOME'])
    changed = (home / 'context-changed').exists()
    if method in ('_x.ai/session/info', 'session/read', 'account/usage/read'):
        with (home / 'context-reads.jsonl').open('a') as out:
            out.write(json.dumps({'method': method, 'params': params}) + '\n')
        if (home / 'context-refuse').exists():
            send({'jsonrpc':'2.0','id':frame['id'],'error':{'code':-32000,'message':'context temporarily unavailable'}})
            return True
    if method == '_x.ai/session/info':
        reply(frame, {'context': {'used': 80 if changed else 40, 'total': 100, 'freeTokens': 60, 'usagePct': 40,
            'messageCount': 2, 'toolCallCount': 1, 'compactionCount': 0, 'autoCompactThresholdPercent': 90,
            'usageCategories': [{'id': 'system', 'label': 'System', 'tokens': 30}, {'id':'messages','label':'Messages','tokens':10}]}})
    elif method == 'session/read':
        items = []
        if (home / 'context-crashed-compact').exists():
            items = [{'itemId':'compact-crashed','kind':'compaction','trigger':'manual',
                'tokensBefore':40,'reason':'crash_inferred'}]
        reply(frame, {'session': {'sessionId': params['sessionId']}, 'history': {'mode':'snapshot', 'items':items or None,
            'snapshot': {'state': {'contextUsage': {'usedTokens': 80 if changed else 40, 'pressure':'warning'},
                'tokenUsage': {'promptTokens':100, 'outputTokens':20, 'totalTokens':120,
                    'cost':{'usd':0.001,'partial':True}}, 'items': items}}}})
    elif method == 'account/usage/read':
        assert params.get('threadId'), 'context usage MUST be thread-scoped'
        reply(frame, {'threadUsage': {'threadId':params['threadId'], 'estimatedUsageCreditsMicros':900,
            'estimatedUsageUsdMicros':None, 'groups':[{'model':'fixture','reasoningEffort':'low','speed':'standard',
                'estimatedUsageCreditsMicros':900,'inputTokens':100,'cachedInputTokens':20,'outputTokens':30,'totalTokens':130}]}})
    elif method == 'config/read':
        reply(frame, {'config':{'model_auto_compact_token_limit':90}, 'layers':[]})
    elif method == 'session/compact':
        if (home / 'compact-refuse').exists():
            send({'jsonrpc':'2.0','id':frame['id'],'error':{'code':-32030,'message':'no_compactable_history'}})
            return True
        reply(frame, {'status':'accepted','commandId':params['commandId']})
        def complete():
            notify('item/completed',{'sessionId':params['sessionId'],'item':{'itemId':params['commandId'],
                'kind':'compaction','status':'completed','outcome':'compacted','trigger':'manual','tokensBefore':40,'tokensAfter':12}})
        threading.Timer(.03,complete).start()
    elif method == 'thread/compact/start':
        if (home / 'compact-refuse').exists():
            send({'jsonrpc':'2.0','id':frame['id'],'error':{'code':-32601,'message':'compaction unsupported'}})
            return True
        reply(frame, {})
        threading.Timer(.03, lambda: notify('item/completed',{'threadId':params['threadId'], 'item':{'type':'contextCompaction','id':'compact-item'}})).start()
    else:
        return False
    return True

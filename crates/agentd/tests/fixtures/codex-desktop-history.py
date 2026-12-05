#!/usr/bin/python3
"""Only owned rollout snapshots are opened; no account or model requests."""
import json, os, pathlib, sys
home=pathlib.Path(os.environ['HOME']); root=pathlib.Path(os.environ['DESKTOP_TEST_ROOT'])
fork_id='550e8400-e29b-41d4-a716-446655440123'
def thread(cwd):
    return {'id':fork_id,'cwd':cwd,'name':'Desktop prefix','historyMode':'paginated','status':{'type':'notLoaded'},'updatedAt':123,'turns':[]}
def answer(r,v): print(json.dumps({'id':r['id'],'result':v}),flush=True)
for line in sys.stdin:
    r=json.loads(line);m=r.get('method');p=r.get('params',{})
    with (root/'vendor-calls.jsonl').open('a') as f:f.write(json.dumps({'method':m,'params':p,'home':str(home)})+'\n')
    if m=='initialize':answer(r,{'userAgent':'codex-desktop-fixture'})
    elif m=='model/list':answer(r,{'data':[{'model':'fixture','displayName':'Fixture','defaultReasoningEffort':'low','supportedReasoningEfforts':[{'reasoningEffort':'low'}]}]})
    elif m=='config/read':answer(r,{'config':{'model_provider':'local-fixture'}})
    elif m=='thread/fork':
        assert p['model']=='fixture' and p['config']['model_reasoning_effort']=='low'
        assert p['modelProvider']=='local-fixture'
        assert p['sandbox']=='read-only' and p['approvalPolicy']=='on-request'
        source=list((home/'.codex/sessions').rglob('*'+p['threadId']+'.jsonl'));assert len(source)==1
        (home/'fork-cwd').write_text(p['cwd'])
        answer(r,{'thread':thread(p['cwd']),'model':'fixture','reasoningEffort':'low'})
    elif m=='thread/read':
        assert p['threadId']==fork_id;answer(r,{'thread':thread((home/'fork-cwd').read_text())})
    elif m=='thread/turns/list':
        assert p['sortDirection']=='desc' and p['itemsView']=='full'
        answer(r,{'data':[{'id':'desktop-original-turn','status':'completed','itemsView':'full','items':[{'type':'userMessage','id':'question','content':[{'type':'text','text':'Desktop first prompt'}]},{'type':'agentMessage','id':'answer','text':'Desktop original answer'}]}],'nextCursor':None})
    elif m=='thread/archive':
        f=next((home/'.codex/sessions').rglob('*'+p['threadId']+'.jsonl'));target=home/'.codex/archived_sessions';target.mkdir(exist_ok=True);f.rename(target/f.name);answer(r,{})
    elif m=='thread/delete':answer(r,{})
    elif m=='thread/list':
        # WSL's own catalog since the desktop app's update of 2026-11-20: its threads beside the CLI's.
        answer(r,{'data':[{'id':'0199aaaa-0000-7000-8000-000000000101','name':'Asked in the app','cwd':'/home/example/t','updatedAt':2,'originator':'Codex Desktop','source':'vscode','status':{'type':'notLoaded'}},
            {'id':'0199aaaa-0000-7000-8000-000000000102','name':'Asked in a terminal','cwd':'/home/example/u','updatedAt':1,'originator':'codex_cli_rs','source':'cli','status':{'type':'notLoaded'}}],'nextCursor':None})
    elif 'id' in r:print(json.dumps({'id':r['id'],'error':{'code':-32601,'message':'Unexpected method '+str(m)}}),flush=True)

#!/usr/bin/python3
"""MSP patchRef + item/readOutput. Document/hunks recorded on Muse 1.4.4;
reference/page envelopes from its public schema. No filesystem patch reads."""
import json, os, sys
from pathlib import Path
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
if '--version' in sys.argv: print('1.4.4');sys.exit(0)
native = 'muse-patch-session'
document = {'files': [
    {'path': 'alpha.txt', 'hunks': [{'oldStart': 1, 'oldLines': 1, 'newStart': 1, 'newLines': 1, 'lines': ['-old', '+漢字']}]},
    {'path': 'beta.txt', 'hunks': [{'oldStart': 1, 'oldLines': 0, 'newStart': 1, 'newLines': 1, 'lines': ['+new file']}]},
]}
stored = json.dumps(document, ensure_ascii=False).encode()
def send(v): print(json.dumps(v), flush=True)
def reply(q, v): send({'jsonrpc': '2.0', 'id': q['id'], 'result': v})
def notify(m, p): send({'jsonrpc': '2.0', 'method': m, 'params': dict(p, sessionId=native)})
for line in sys.stdin:
    q=json.loads(line);m=q.get('method');p=q.get('params',{})
    if m=='initialize': reply(q, {'schema': {'version':1}, 'serverInfo': {'name':'muse','version':'1.4.4'}})
    elif m in ('session/start','session/resume'): reply(q, {'session': {'sessionId':native,'modelId':'fixture','providerId':'meta','approvalMode':{'mode':'promptUnmatched'}}, 'viewCursor':''})
    elif m=='model/list': reply(q, {'models':[{'modelId':'fixture'}]})
    elif m=='turn/start':
        turn=p['commandId'];bad=any('bad-page' in i.get('text','') for i in p['input'])
        notify('turn/started', {'turnId':turn,'commandId':turn})
        reply(q, {'commandId':turn,'status':'accepted','turnId':turn,'disposition':'started','startedNewTurn':True})
        item={'itemId':'bad' if bad else 'patch','kind':'toolCall','turnId':turn,'tool':'apply_patch','args':'{"path":"bad.txt"}' if bad else '{}','status':'inProgress','revision':1,
              'patchRef':{'id':'bad-page' if bad else 'patch-body','availability':'available','kind':'tool_patch','mediaType':'application/json','byteLen':len(stored),'uri':'file:///unowned/patch.json'}}
        notify('item/updated', {'item':item})
        notify('item/completed', {'item':dict(item,status='completed',revision=2)})
        if not bad:
            notify('item/completed', {'item':dict(item,status='completed',revision=2)})
            notify('item/completed', {'item':{'itemId':'missing','kind':'toolCall','turnId':turn,'tool':'edit_file','args':'{"path":"unavailable.txt"}','status':'completed','revision':1,
                                            'patchRef':{'id':'missing','availability':'missing','kind':'tool_patch','mediaType':'application/json','byteLen':0,'uri':'file:///unowned/patch.json'}}})
        notify('turn/completed', {'turnId':turn,'terminal':'completed'})
    elif m=='item/readOutput':
        with (Path(os.environ['HOME'])/'patch-reads').open('a') as f:f.write(json.dumps(p)+'\n')
        assert p['sessionId']==native and p['itemId'] in ('patch','bad')
        start=p['offsetBytes'];end=min(start+17,len(stored))
        while True:
            try:text=stored[start:end].decode();break
            except UnicodeDecodeError:end-=1
        reply(q, {'content':text,'byteLen':end-start,'encoding':'utf8','mediaType':'application/json','offsetBytes':start+(1 if p['outputRef']=='bad-page' else 0),'eof':end==len(stored)})
    elif 'id' in q: reply(q, {'commandId':p.get('commandId'),'status':'accepted'})

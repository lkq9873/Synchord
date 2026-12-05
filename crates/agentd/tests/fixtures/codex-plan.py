#!/usr/bin/python3
"""Isolated native proposed-plan decision fixture; no account or model."""
import json, os, sys
from pathlib import Path
if '--version' in sys.argv:
    print('codex-cli 0.169.0');sys.exit(0)
root=Path(os.environ['HOME']);case=os.environ.get('PLAN_CASE','');db=root/'native-threads.json'
threads=json.loads(db.read_text()) if db.exists() else []; modes={}; running={};seq=0
history_file=root/'native-history.json';history=json.loads(history_file.read_text()) if history_file.exists() else {}

def reply(q,r): print(json.dumps({'id':q['id'],'result':r}),flush=True)
def error(q,s): print(json.dumps({'id':q['id'],'error':{'code':-32600,'message':s}}),flush=True)
def note(m,tid,**p): print(json.dumps({'method':m,'params':{'threadId':tid,**p}}),flush=True)
def complete(tid,turn,status='completed'):
    running.pop(tid,None)
    if tid in history:history[tid]['status']=status;history_file.write_text(json.dumps(history))
    note('turn/completed',tid,turn={'id':turn,'status':status})

for line in sys.stdin:
    q=json.loads(line)
    with (root/'calls.jsonl').open('a') as f:f.write(json.dumps(q)+'\n')
    if 'method' not in q or 'id' not in q:continue
    m=q['method'];p=q.get('params',{});tid=p.get('threadId')
    if m=='initialize':reply(q,{})
    elif m=='model/list':reply(q,{'data':[{'model':'fixture','displayName':'Fixture','defaultReasoningEffort':'low','isDefault':True,'supportedReasoningEfforts':[{'reasoningEffort':'low'}]}]})
    elif m=='thread/start':
        tid='thread-'+str(len(threads));threads.append(tid);db.write_text(json.dumps(threads));modes[tid]='default';reply(q,{'thread':{'id':tid}})
    elif m=='thread/resume':
        assert tid in threads;modes[tid]='plan';reply(q,{'thread':{'id':tid},'collaborationMode':{'mode':'plan'}})
    elif m=='thread/settings/update':
        if p.get('collaborationMode',{}).get('mode')=='default' and case in ['mode-refused','mode-malformed']:
            if case=='mode-refused':error(q,'fixture refused Default')
            else:reply(q,None)
        else:
            if 'collaborationMode' in p:modes[tid]=p['collaborationMode']['mode']
            reply(q,{})
    elif m=='thread/prepareApprovedPlan':
        assert tid!='thread-0' and p['markdown']=='# Approved plan\n1. Do the owned work.'
        if case=='prepare-refused':error(q,'fixture cannot prepare approved plan')
        else:reply(q,{'prompt':'Prepared native prompt.'})
    elif m=='thread/delete':
        assert tid!='thread-0' and tid not in running;reply(q,{})
    elif m=='thread/turns/list':
        assert p['limit']==1 and p['itemsView']=='full' and p['sortDirection']=='desc'
        if case=='history-refused':error(q,'fixture history unavailable')
        elif case=='history-malformed':reply(q,{'data':[{'id':'broken','status':'completed'}]})
        else:reply(q,{'data':[history[tid]] if tid in history else []})
    elif m=='thread/goal/get':reply(q,{'goal':None})
    elif m=='thread/backgroundTerminals/list':reply(q,{'data':[]})
    elif m=='thread/unsubscribe':reply(q,{'status':'unsubscribed'})
    elif m=='turn/start':
        if case=='start-refused' and p['input'][0]['text']=='Prepared native prompt.':
            error(q,'fixture rejected prepared start');continue
        seq+=1;turn='native-turn-'+str(seq);running[tid]=turn;text=p['input'][0]['text']
        history[tid]={'id':turn,'status':'inProgress','items':[{'type':'userMessage','clientId':p.get('clientUserMessageId')}]}
        note('turn/started',tid,turn={'id':turn,'status':'inProgress'});reply(q,{'turn':{'id':turn}})
        if text in ['Implement the plan.','Prepared native prompt.']:
            assert modes[tid]=='default' and p['collaborationMode']['mode']=='default'
            note('item/completed',tid,turnId=turn,item={'id':'answer','type':'agentMessage','text':'IMPLEMENTED'});complete(tid,turn)
        elif text=='prose':
            note('item/completed',tid,turnId=turn,item={'id':'prose','type':'agentMessage','text':'This is only prose, not a plan item.'});complete(tid,turn)
        else:
            note('item/plan/delta',tid,turnId=turn,itemId='plan',delta='INCOMPLETE STREAM MUST NOT BE THE PLAN')
            note('item/completed',tid,turnId=turn,item={'id':'plan','type':'plan','text':'# Approved plan\n1. Do the owned work.'})
            history[tid]['items'].append({'type':'plan','text':'# Different native plan' if case=='history-changed' else '# Approved plan\n1. Do the owned work.'})
            if text=='empty-final':note('item/completed',tid,turnId=turn,item={'id':'empty','type':'plan','text':''})
            if text!='hold':complete(tid,turn,'interrupted' if text=='cancelled' else 'completed')
    elif m=='turn/steer':
        turn=running[tid]
        if case=='steer-refused':
            complete(tid,turn)
            error(q,'no active turn to steer')
        elif p['input'][0]['text']=='replace plan':
            note('item/completed',tid,turnId=turn,item={'id':'revised','type':'plan','text':'# Revised plan after steering'})
            history[tid]['items'].append({'type':'plan','text':'# Revised plan after steering'})
            complete(tid,turn)
            reply(q,{'turnId':turn})
        else:reply(q,{'turnId':turn})
    elif m=='turn/interrupt':
        reply(q,{})
        if tid in running:complete(tid,running[tid],'interrupted')
    else:reply(q,{})

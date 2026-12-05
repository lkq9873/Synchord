#!/usr/bin/python3
import sys,json,os
from pathlib import Path
if '--version' in sys.argv:print('2.1.300 (Claude Code)');sys.exit(0)
def arg(name,default=None):
    if name in sys.argv:return sys.argv[sys.argv.index(name)+1]
    for word in sys.argv:
        if word.startswith(name+'='):return word[len(name)+1:]
    return default
root=Path(os.environ['HOME'])
log=open(root/'native-calls.jsonl','a')
def record(value):log.write(json.dumps(value)+'\n');log.flush()
record(dict(kind='launch',pid=os.getpid(),argv=sys.argv[1:],cwd=os.getcwd()))
flags=json.loads(arg('--settings','{}'));variant=arg('--agent','')
model=arg('--model','haiku' if variant=='owned' else 'default')
real=lambda:'claude-haiku-5-5' if model=='haiku' else 'claude-opus-5-5'
permission=arg('--permission-mode','default');effort=arg('--effort','low');sid=arg('--resume',arg('--session-id','catalog'))
def send(value):print(json.dumps(value),flush=True)
def control(rid,result):send(dict(type='control_response',response=dict(subtype='success',request_id=rid,response=result)))
def init():
    v=dict(models=[dict(value='default',resolvedModel='claude-opus-5-5',displayName='Default',supportedEffortLevels=['low','high','xhigh']),dict(value='haiku',resolvedModel='claude-haiku-5-5',displayName='Haiku',supportedEffortLevels=['low','high'])],commands=[dict(name='output-style',description='Choose output style'),dict(name='advisor',description='Let Claude consult a stronger model at key moments',argumentHint='[opus|sonnet|off]'),dict(name='autocompact',description='Set how full the context gets before auto-summarizing',argumentHint='[auto|<tokens>]')],fast_mode_state='on' if flags.get('fastMode') else 'off')
    if not os.environ.get('NO_CHOICES'):
        v.update(agents=[dict(name='owned',description='Owned persona from '+os.getcwd(),model='haiku')],output_style=flags.get('outputStyle','default'),available_output_styles=['default','Concise','Owned','Refused','Ignored'])
    return v
for line in sys.stdin:
    q=json.loads(line);record(dict(kind='frame',pid=os.getpid(),frame=q))
    if q.get('type')=='control_request':
        rid=q['request_id'];p=q['request'];method=p['subtype']
        if method=='initialize':control(rid,init())
        elif method=='get_settings':
            settings=dict(applied=dict(model=real(),effort=flags.get('effortLevel') or effort,ultracode=flags.get('effortLevel')=='ultracode',advisor='claude-opus-5-5' if flags.get('advisorModel')=='opus' else None))
            if not (root/'missing-style-readback').exists():settings['effective']=dict(flags)
            control(rid,settings)
        elif method=='apply_flag_settings':
            if p.get('settings',{}).get('outputStyle')=='Refused':send(dict(type='control_response',response=dict(subtype='error',request_id=rid,error='fixture: style refused')))
            elif p.get('settings',{}).get('outputStyle')=='Ignored':control(rid,{})
            else:flags=p['settings'];control(rid,{})
        elif method=='set_model':model=p['model'];control(rid,{})
        elif method=='set_permission_mode':permission=p['mode'];control(rid,{})
        elif method=='get_usage':control(rid,{})
        else:control(rid,{})
    elif q.get('type')=='user':
        if q['message']['content']=='HOLD':continue
        text='AGENT='+variant+' STYLE='+flags.get('outputStyle','default')
        send(dict(type='system',subtype='init',session_id=sid,model=real(),permission_mode=permission))
        if q['message']['content']=='BUSY' and flags.get('fallbackModel'):send(dict(type='system',subtype='model_fallback',trigger='overloaded',original_model=real(),fallback_model=flags['fallbackModel'][0],content='Switched to '+flags['fallbackModel'][0]+' due to high demand for '+real(),session_id=sid))
        send(dict(type='assistant',message=dict(content=[dict(type='text',text=text)])))
        send(dict(type='result',subtype='success',result=text,is_error=False,stop_reason='end_turn'))
        send(dict(type='system',subtype='session_state_changed',state='idle'))
record(dict(kind='closed',pid=os.getpid()))

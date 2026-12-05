#!/usr/bin/python3
import json,sys
from pathlib import Path
root=Path(__file__).parent
for line in sys.stdin:
 q=json.loads(line)
 with (root/'health-calls.jsonl').open('a') as f:f.write(json.dumps(q)+'\n')
 if 'id' not in q:continue
 method=q.get('method')
 if method=='account/read':
  assert q['params'].get('refreshToken') is False
  result={'account':{'type':'chatgpt','email':'person@example.invalid','planType':'plus'}}
 elif method=='account/rateLimits/read':
  print(json.dumps({'id':q['id'],'error':{'code':-32601,'message':'Quota unavailable'}}),flush=True);continue
 else:result={}
 print(json.dumps({'id':q['id'],'result':result}),flush=True)

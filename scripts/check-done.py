#!/usr/bin/env python3
"""A job is done only when every one of its rows was built, then checked by somebody else.
docs/parity/status.tsv: row id, built|checked|blocked, who, evidence (test name, screenshot or what was seen).
usage: check-done.py JOB|all"""
import pathlib,sys
p=pathlib.Path(__file__).resolve().parent.parent/'docs/parity'
T=lambda f:[l.split('\t') for l in f.read_text().splitlines() if l.strip()] if f.exists() else []
job=dict(T(p/'jobs.tsv')); drop={r[0] for f in (p/'areas').glob('???.tsv') for r in T(f) if r[3]=='drop'}
st={}
for r in T(p/'status.tsv'):
    if len(r)!=4 or r[0] not in job or not all(c.strip() for c in r): sys.exit(f'bad status line: {r}')
    st.setdefault(r[0],{})[r[1]]=(r[2],r[3])
want=[k for k in job if k not in drop and sys.argv[1] in('all',job[k])]
if not want: sys.exit('no such job')
bad=0
for k in want:
    s=st.get(k,{}); why=None
    if 'built' not in s: why='not built'
    elif 'checked' not in s: why='not checked'
    elif s['built'][0]==s['checked'][0]: why='checked by whoever built it'
    elif 'blocked' in s: why='blocked: '+s['blocked'][1]
    if why: bad+=1; print(k,why)
print(len(want)-bad,'of',len(want),'done'); sys.exit(bad>0)

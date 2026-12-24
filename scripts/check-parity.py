#!/usr/bin/env python3
"""Fail if any Android source file or string isn't accounted for in the ledger.
usage: check-parity.py docs/parity/source [AREA]"""
import re,sys,pathlib
root=pathlib.Path(__file__).resolve().parent.parent/'docs/parity/areas'
d=pathlib.Path(sys.argv[1]); only=sys.argv[2:]; bad=0; total={}
V={'port','adapt','replace','drop','ask'}; ids=set(); rows={}
def tsv(p): return [l.split('\t') for l in p.read_text().splitlines() if l.strip() and not l.startswith('#')] if p.exists() else []
def err(m):
    global bad; bad+=1; print('  !',m)
areas=sorted(f.stem for f in d.glob('*.files'))
for a in areas:
    for r in tsv(root/f'{a}.tsv'):
        if len(r)!=7: err(f'{a}: {len(r)} columns, want 7: {r[0]}'); continue
        if r[0] in ids: err(f'duplicate id {r[0]}')
        if not re.fullmatch(a+r'-\d{3}',r[0]): err(f'bad id {r[0]}')
        if r[3] not in V: err(f'{r[0]}: verdict {r[3]}')
        if any(not c.strip() for c in r): err(f'{r[0]}: empty column')
        ids.add(r[0]); total[r[3]]=total.get(r[3],0)+1
for a in only or areas:
    if not (root/f'{a}.tsv').exists(): err(f'{a}.tsv missing')
    for kind in('files','strings'):
        want=set((d/f'{a}.{kind}').read_text().split()); have={}
        for r in tsv(root/f'{a}.{kind}.tsv'):
            if len(r)!=2: err(f'{a}.{kind}: want 2 columns: {r}'); continue
            have[r[0]]=r[1]
        for m in sorted(want-set(have)): err(f'{a}: {kind} not accounted for: {m}')
        for k,v in have.items():
            if v.startswith('none:') and len(v)>8: continue
            for i in re.split(r'[ ,]+',v.strip()):
                if i.split('-')[0] in areas and (root/f"{i.split('-')[0]}.tsv").exists() and i not in ids: err(f'{a}: {k} points at unknown {i}')
                elif i.split('-')[0] not in areas: err(f'{a}: {k}: bad target {i}')
print('features',len(ids),total,'problems',bad); sys.exit(bad>0)

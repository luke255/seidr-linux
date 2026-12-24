#!/usr/bin/env python3
"""Merge docs/parity/audit/*.new.tsv and *.fix.tsv into the areas. Run once per audit round."""
import pathlib,collections,sys
p=pathlib.Path(__file__).resolve().parent.parent/'docs/parity'; dry='--dry' in sys.argv
col={'feature':1,'behaviour':2,'verdict':3,'linux':4,'source':5,'check':6}
rows={}; order=collections.defaultdict(list)
for f in sorted((p/'areas').glob('???.tsv')):
    for l in f.read_text().splitlines():
        r=l.split('\t'); rows[r[0]]=r; order[f.stem].append(r[0])
seen=collections.defaultdict(list); bad=0
for f in sorted((p/'audit').glob('*.fix.tsv')):
    for l in f.read_text().splitlines():
        if not l.strip(): continue
        r=l.split('\t')
        if len(r)!=4 or r[0] not in rows or r[1] not in col: print('BAD',f.name,r[:2],len(r)); bad=1; continue
        seen[r[0],r[1]].append((f.name,r[2],r[3]))
for k,v in seen.items():
    if len(v)>1:
        print('CONFLICT',k)
        for n,t,w in v: print('   ',n,'|',t,'| WHY',w)
        print('    ORIG',rows[k[0]][col[k[1]]])
    rows[k[0]][col[k[1]]]=v[-1][1]
n=0
for f in sorted((p/'audit').glob('*.new.tsv')):
    for l in f.read_text().splitlines():
        if not l.strip(): continue
        r=l.split('\t')
        if len(r)!=7 or r[0] not in order: print('BAD',f.name,r[:2],len(r)); bad=1; continue
        a=r[0]; r[0]=f'{a}-{len(order[a])+1:03d}'; rows[r[0]]=r; order[a].append(r[0]); n+=1; print('NEW',r[0],r[3],r[1],'|',r[2][:160])
print(len(seen),'cells fixed',n,'rows added'); 
if bad: sys.exit('fix the BAD lines first')
if not dry:
    for a,ids in order.items(): (p/'areas'/f'{a}.tsv').write_text('\n'.join('\t'.join(rows[i]) for i in ids)+'\n')

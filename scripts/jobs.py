#!/usr/bin/env python3
"""Give every feature row exactly one job; write docs/parity/jobs.tsv and print each job's size.
Later entries win, so single rows can be moved by adding a line."""
import pathlib,re,sys,collections
p=pathlib.Path(__file__).resolve().parent.parent/'docs/parity'
J='''
F1 LIB:226-227,229 SET:116-118,128-152
A1 LIB:1-70,231-232 SET:74,88-90,96-99,102-104,141-142
A2 ACC:1-86,170 SET:7,39-46,67-73,75,82-83,92-94
A3 PLY:1-90,161 SET:25-36,64
A4 LIB:80-108,202-225,228,230 SET:1-6,8-16,91,95,101,108
A5 LIB:71-79,109-201,233-235 SET:49,57-63
A6 PLY:91-160,162-166 SET:28,87,143
B1 SYN:1-89,190 SET:84-86
B2 SYN:90-130,161-189 SET:37-38,80-81
B3 SYN:131-160
B4 SMT:65-92,109-126
B5 SMT:1-64,127-146 SET:51
B6 ACC:87-136,171 SMT:93-108 SET:47-48,52-55,65,100,105-106
B7 ACC:137-169 SET:17-24,50,56,66,76-79,107,109-115,119-127
C1 CON:1-28,66-119,154-156,160,163-164 SET:16,31
C2 CON:29-65,157-159,161-162,165
C3 SHR:1-63
C4 SHR:161-191
C5 SHR:64-141
D1 CON:120-153
D2 VIS:1-127 SET:17-24
D3 WRP:1-128
D4 SHR:142-160
A4 LIB:201
A6 LIB:206
C2 CON:41,143 LIB:206
D1 CON:127,143
B1 SYN:131
B3 SYN:131
A1 SET:144
A2 LIB:226
A5 LIB:227 SET:137
B2 SET:128,136
B6 SET:134
C1 SET:146
C5 SET:148-149
D2 LIB:229
D3 SET:145
'''
rows={}
for f in sorted((p/'areas').glob('???.tsv')):
    for l in f.read_text().splitlines(): r=l.split('\t'); rows[r[0]]=r
job={}
for l in J.split('\n'):
    if not l.strip(): continue
    j,*parts=l.split()
    for x in parts:
        a,rs=x.split(':')
        for r in rs.split(','):
            lo,_,hi=r.partition('-')
            for i in range(int(lo),int(hi or lo)+1):
                k=f'{a}-{i:03d}'
                if k not in rows: sys.exit(f'{j}: no row {k}')
                job[k]=j
miss=[k for k in rows if k not in job]
if miss: sys.exit(f'no job for {len(miss)} rows: {miss}')
(p/'jobs.tsv').write_text('\n'.join(f'{k}\t{job[k]}' for k in sorted(rows))+'\n')
n=collections.Counter(job[k] for k in rows if rows[k][3]!='drop'); q=collections.defaultdict(list)
for k in rows:
    if rows[k][3]=='ask': q[job[k]].append(k)
for j in sorted(n,key=lambda j:('FABCD'.index(j[0]),j)): print(j,n[j],'questions:',' '.join(q[j]) or '-')
print('rows',len(rows),'to build',sum(n.values()))

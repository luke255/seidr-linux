#!/usr/bin/env python3
"""Give every user-visible string to one area (the one that uses it most).
usage: assign-strings.py <android checkout> <areas dir>"""
import re,sys,pathlib,collections
main=pathlib.Path(sys.argv[1])/'app/src'; d=pathlib.Path(sys.argv[2])
names=[]
for x in sorted((main/'main/res/values').glob('strings*.xml')):
    names+=re.findall(r'<(?:string|plurals|string-array) name="([^"]+)"',x.read_text())
use=collections.defaultdict(collections.Counter)
for fl in d.glob('*.files'):
    for f in fl.read_text().split():
        for n in re.findall(r'R\.(?:string|plurals|array)\.(\w+)',(main/f).read_text(errors='replace')): use[n][fl.stem]+=1
out=collections.defaultdict(list)
for n in names: out[use[n].most_common(1)[0][0] if use[n] else 'SET'].append(n)
for a in [f.stem for f in d.glob('*.files')]:
    (d/f'{a}.strings').write_text('\n'.join(out[a])+'\n'); print(a,len(out[a]))
print('total',len(names),'unused in code (given to SET)',[n for n in names if not use[n]])

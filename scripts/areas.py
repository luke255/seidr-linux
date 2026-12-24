#!/usr/bin/env python3
"""Assign every Android source and test file to exactly one inventory area.
usage: areas.py <android checkout> <out dir>"""
import re,sys,pathlib
A=[ # first match wins
('SYN','sync/|data/db/|Downloads?Screen'),
('CON','connect/|cast/|DevicesDialog|PlayWhere|SignInDevice|SignedOut|SharedPool'),
('SHR','share/|TogetherDialog|JoinRequests|Listening(?!Reporter)|data/Listening|ListeningReporter|HiddenLists'),
('VIS','vis/|VisualiserSettings|PresetPack'),
('WRP','[Ww]rapped|StoryMusic|ui/components/Share(Card|Picture)|WrappedMaker'),
('ACC','ui/accounts/|data/(Account|Accounts|Avatars|Kid|Locks|Profiles|SettingsSync|SyncedRules|Secrets|ClientCert)|KidGate|KidAccounts|LoginScreen|CertImport|debug/'),
('SMT','Smart|History|BadReports|ReportMenu|Stock|PictureCrop|PictureFrame|PlaylistPictures|PlaylistPicture'),
('PLY','playback/|ui/player/|Lyrics|SongClock|widget/'),
('SET','update/|SettingsScreen|SettingsCards|data/Settings|Permission|Licences|LogScreen|LogExport|WhatsNew|OlderAndroid|Updat|Changelog|PlainHttp|SeidrApp|MainActivity|Graph|Demo|/live/'),
('LIB','.'),
]
root=pathlib.Path(sys.argv[1])/'app/src'; out=pathlib.Path(sys.argv[2]); out.mkdir(parents=True,exist_ok=True)
got={a:[] for a,_ in A}
for f in sorted(root.rglob('*')):
    if f.suffix not in('.kt','.cpp') or 'projectm' in str(f).split('cpp/')[-1].lower() and 'cpp/' in str(f): continue
    p=str(f.relative_to(root))
    if not re.match(r'(main|test|debug|demo|release|androidTest)/',p): continue
    for a,r in A:
        if re.search(r,p): got[a].append(p); break
for a,fs in got.items():
    (out/f'{a}.files').write_text('\n'.join(fs)+'\n')
    n=sum(len((root/x).read_text(errors='replace').splitlines()) for x in fs)
    print(a,len(fs),'files',n,'lines')

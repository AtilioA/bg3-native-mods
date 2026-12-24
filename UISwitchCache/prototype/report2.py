"""Collapse recursion and show where non-idle switch time goes."""
import json,collections,sys
d=json.load(open(sys.argv[1])); K={0x21329b0:'FILE OPEN',0x476b420:'PARSE',0x12117b0:'state machine',0x20c53d0:'RESTORE',0x20c2fd0:'VIEW UPDATE',0x1212740:'REBUILD',0x12137d0:'TEARDOWN',0x4709150:'SetAppRes'}
for to in (1,0):
    runs=[o for o in d if o['to']==to]; n=len(runs); inc=collections.Counter(); slf=collections.Counter(); par=collections.defaultdict(collections.Counter); tot=lost=0; ph=collections.Counter()
    for o in runs:
        s=o['s']
        for (t,st,fr),(t2,_,_) in zip(s,s[1:]):
            dt=min(t2-t,20)/n
            if 0x1210280 not in fr:
                if not(0x4176870 in fr and 0x4123320 in fr and len(fr)<9): lost+=dt
                continue
            fr=fr[:fr.index(0x1210280)+1]; tot+=dt; slf[fr[0]]+=dt
            for f in set(fr): inc[f]+=dt
            for a,b in set(zip(fr,fr[1:])): par[a][b]+=dt
            ph[next((K[f] for f in reversed(fr) if f in K and f!=0x12117b0),'other')]+=dt
    print(f'\nTO {to}: {tot:.0f} ms under Update, {lost:.0f} not attributed; phases',{k:round(v) for k,v in ph.most_common()}, [o['frames'][1:4] for o in runs][:3])
    print('INCL',[(f'{f:x}',round(v)) for f,v in inc.most_common(48)])
    print('SELF',[(f'{f:x}',round(v,1)) for f,v in slf.most_common(14)])

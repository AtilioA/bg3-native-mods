"""Top-down tree of results/profile.json. Weight = wall time to the next sample."""
import json,collections,sys
d=json.load(open('results/profile.json')); mn=float(sys.argv[1]) if len(sys.argv)>1 else .06
for to in (1,0):
    runs=[o for o in d if o['to']==to]; T=[0,collections.OrderedDict()]; self_=collections.Counter(); inc=collections.Counter()
    for o in runs:
        s=o['s']
        for (t,st,fr),(t2,_,_) in zip(s,s[1:]):
            dt=min(t2-t,20)/len(runs)
            if 0x1210280 not in fr: continue
            fr=fr[:fr.index(0x1210280)+1][::-1]; n=T; n[0]+=dt; self_[fr[-1]]+=dt
            for f in set(fr): inc[f]+=dt
            for f in fr: n=n[1].setdefault(f,[0,{}]); n[0]+=dt
    print('\n=== TO',to,'ms under GameUI::Update',round(T[0]))
    def p(n,dep,par):
        for f,c in sorted(n[1].items(),key=lambda x:-x[1][0]):
            if c[0]>=mn*T[0] and dep<26:
                one=len([1 for z in c[1].values() if z[0]>=mn*T[0]])
                print('  '*dep+f'{f:x} {c[0]:.0f}'); p(c,dep+1,c[0])
    p(T,0,0)
    print('SELF',[(hex(f),round(v,1)) for f,v in self_.most_common(16)])

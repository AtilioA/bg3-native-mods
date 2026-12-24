import sys,json,os,lz4.block,zstandard,zlib
from pathlib import Path

mod = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(mod.parent / "LoadProfiler/tools/static"))
import pak

d = json.loads((mod / "prototype/results/world-switches.json").read_text(encoding="utf-8"))
want={'pad':d[0]['x'],'kbm':d[1]['x']}
idx={}
for p in ['Game.pak','Patch8_HotFix9.pak','Patch8_HotFix10.pak','Patch8_HotFix11.pak']:
    for n,off,part,fl,sz,un in pak.index(pak.D+p)[1]:
        if n.lower().endswith('.xaml'): idx.setdefault(n.split('GUI/',1)[-1].lower(),[]).append((p,n,off,part,fl,sz,un))
print('xaml in paks',len(idx)); miss=[]
order={}
for k,x in want.items():
    order[k]=[]
    for u,*_ in x:
        key=u.split('component/')[-1].lower(); e=idx.get(key)
        if u.startswith('/') and not u.startswith(('/Core','/MainUI')) or not e: miss.append(u); continue
        p,n,off,part,fl,sz,un=e[-1]
        with open(pak.D+p,'rb') as f: f.seek(off); b=f.read(sz)
        m=fl&15; b={0:lambda:b,1:lambda:zlib.decompress(b),2:lambda:lz4.block.decompress(b,uncompressed_size=un),3:lambda:zstandard.decompress(b,max_output_size=un)}[m]()
        o='x/'+key.replace('/','_'); os.makedirs('x',exist_ok=True); open(o,'wb').write(b); order[k].append(o)
for k,v in order.items(): open(k+'.txt','w').write('\n'.join(v)); print(k,len(v),'files',sum(os.path.getsize(f) for f in v),'bytes, biggest',sorted((os.path.getsize(f),f) for f in v)[-4:])
print('missing',len(miss),miss[:12])

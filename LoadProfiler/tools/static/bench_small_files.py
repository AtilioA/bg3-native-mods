import mmap,time,lz4.block,struct,collections,re
from pak import index,D
tot=0
jobs=[]
for pk in('Gustav.pak','Shared.pak','GustavX.pak'):
    v,o=index(D+pk)
    s=[e for e in o if re.match(r'Public/[^/]+/(Flags|MultiEffectInfos|ApprovalRatings|Tags|TimelineTemplates)/',e[0])]
    c=collections.Counter('/'.join(e[0].split('/')[1:3]) for e in s); print(pk,len(s),dict(c))
    jobs.append((pk,s))
for rep in range(2):
    t=time.perf_counter(); n=0; ub=0; heads=collections.Counter(); one=0
    for pk,s in jobs:
        f=open(D+pk,'rb'); m=mmap.mmap(f.fileno(),0,access=mmap.ACCESS_READ)
        for name,off,part,flg,sz,un in s:
            d=m[off:off+sz]
            if flg&15==2: d=lz4.block.decompress(d,uncompressed_size=un)
            n+=1; ub+=len(d); heads[d[:4]+d[4:8]]+=1
    print(f'one mapping: {n} files {ub/1e6:.1f}MB {time.perf_counter()-t:.3f}s',heads.most_common(3))
# per-file map/unmap like the game does
t=time.perf_counter(); n=0
for pk,s in jobs:
    f=open(D+pk,'rb')
    for name,off,part,flg,sz,un in s:
        a=off&~0xffff
        m=mmap.mmap(f.fileno(),off-a+sz,access=mmap.ACCESS_READ,offset=a); d=m[off-a:off-a+sz]; m.close()
        if flg&15==2: d=lz4.block.decompress(d,uncompressed_size=un)
        n+=1
print(f'map per file: {n} files {time.perf_counter()-t:.3f}s')

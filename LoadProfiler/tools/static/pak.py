import struct,lz4.block,sys,time,collections,os,pickle
D="C:/Program Files (x86)/Steam/steamapps/common/Baldurs Gate 3/Data/"
def index(p):
    with open(p,'rb') as f:
        h=f.read(64); assert h[:4]==b'LSPK',p
        ver,off,size,fl,pri=struct.unpack_from('<IQIBB',h,4); f.seek(off); n,cs=struct.unpack('<II',f.read(8)); 
        d=lz4.block.decompress(f.read(cs),uncompressed_size=n*272)
    out=[]
    for i in range(n):
        e=d[i*272:i*272+272]; name=e[:256].split(b'\0')[0].decode(); lo,hi,part,flg,sz,un=struct.unpack_from('<IHBBII',e,256); out.append((name,lo|hi<<32,part,flg,sz,un))
    return ver,out
if __name__=='__main__':
    for pk in ('Gustav','Shared','Engine','Game','GustavX','VoiceMeta','Patch'):
        q=[x for x in os.listdir(D) if x.lower().startswith(pk.lower()) and x.endswith('.pak')]+[x for x in os.listdir(D+'Localization') if x.lower().startswith(pk.lower()) and x.endswith('.pak')]
        for x in q:
            p=D+x if os.path.exists(D+x) else D+'Localization/'+x
            try: v,o=index(p)
            except Exception as e: print(x,'ERR',e); continue
            c=collections.Counter(); b=collections.Counter(); u=collections.Counter(); m=collections.Counter()
            for n,of,part,flg,sz,un in o:
                k='/'.join(n.split('/')[:3]); c[k]+=1;b[k]+=sz;u[k]+=un or sz; m[flg&15]+=1
            print(f'{x} v{v} {len(o)} files compression{dict(m)}'); 
            for k,z in c.most_common(9): print(f'   {z:7} {b[k]/1e6:9.1f}MB -> {u[k]/1e6:9.1f}MB {k}')

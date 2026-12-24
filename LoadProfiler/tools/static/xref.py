import sys,struct,pefile,numpy as np,bisect,capstone,os,re
P=os.path.join(os.path.dirname(os.path.abspath(__file__)),'cur.exe')
pe=pefile.PE(P,fast_load=True); B=pe.OPTIONAL_HEADER.ImageBase
raw=open(P,'rb').read()
img=bytearray(pe.OPTIONAL_HEADER.SizeOfImage)
for s in pe.sections:
    d=raw[s.PointerToRawData:s.PointerToRawData+min(s.SizeOfRawData,s.Misc_VirtualSize)]; img[s.VirtualAddress:s.VirtualAddress+len(d)]=d
img=bytes(img); a=np.frombuffer(img,np.uint8)
sec={s.Name.rstrip(b'\0').decode():(s.VirtualAddress,s.Misc_VirtualSize) for s in pe.sections}
tv,ts=sec['.text']; pv,ps=sec['.pdata']
pd=np.frombuffer(img[pv:pv+ps//12*12],'<u4').reshape(-1,3); pd=pd[pd[:,0]>0]; starts=pd[:,0].tolist()
def fn(r):
    i=bisect.bisect_right(starts,r)-1
    if i<0 or r>=pd[i,1]: return None
    b=int(pd[i,0]);e=int(pd[i,1]);u=int(pd[i,2])
    while img[u]>>3&4:   # chained
        n=img[u+2]; o=u+4+((n+1)&~1)*2; b,_,u=struct.unpack_from('<III',img,o)
    return b
t=a[tv:tv+ts]
_d=None
def disp():
    global _d
    if _d is None:
        n=ts-4; _d=np.zeros(n,np.int64)
        x=t[:n].astype(np.uint32)|t[1:n+1].astype(np.uint32)<<8|t[2:n+2].astype(np.uint32)<<16|t[3:n+3].astype(np.uint32)<<24
        _d=x.view(np.int32).astype(np.int64)+np.arange(n)+4+tv
    return _d
def refs(r): # rel32 to r at end of insn (also +1,+4 imm)
    out=[]
    for k in (0,1,2,4):
        for h in np.nonzero(disp()==r-k)[0]:
            out.append((int(h)+tv,k))
    return out
def callers(r): return [h-1 for h,k in refs(r) if k==0 and img[h-1] in(0xe8,0xe9)]
def strs(p):
    return [m.start() for m in re.finditer(p,img)]
imports={}
pe.parse_data_directories([1])
for d in pe.DIRECTORY_ENTRY_IMPORT:
    for i in d.imports:
        if i.name: imports[i.address-B]=i.name.decode()
md=capstone.Cs(capstone.CS_ARCH_X86,capstone.CS_MODE_64)
def s_at(r):
    if not(sec['.rdata'][0]<=r<sec['.rdata'][0]+sec['.rdata'][1]): return ''
    b=img[r:r+70].split(b'\0')[0]
    return repr(b.decode()) if len(b)>3 and all(32<=c<127 for c in b) else ''
def dis(r,n=400,end=None):
    f=r
    i=bisect.bisect_right(starts,r)-1; e=end or int(pd[i,1])
    for ins in md.disasm(img[r:min(e,r+n*8)],r):
        x=''
        m=re.search(r'rip ([+-]) (0x[0-9a-f]+)',ins.op_str)
        if m:
            q=ins.address+ins.size+int(m[1]+m[2],16); x=f'; {q:x} {imports.get(q,"")} {s_at(q)}'
        print(f'{ins.address:x} {ins.mnemonic} {ins.op_str} {x}'); n-=1
        if n<=0:break
def H(l): return ' '.join(f'{x:x}' if x is not None else '-' for x in l)

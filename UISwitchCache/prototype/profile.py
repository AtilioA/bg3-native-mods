"""Stack-sample the UI thread during cached switches. Usage: profile.py PID ROUNDS"""
import sys,time,ctypes as C,struct,bisect,json,pathlib,threading,frida
from ctypes import wintypes as w
sys.path.insert(0,'decompiled'); import bg3re as R
k=C.WinDLL('kernel32',use_last_error=True); pid=int(sys.argv[1]); N=int(sys.argv[2])
k.OpenProcess.restype=k.OpenThread.restype=w.HANDLE
k.ReadProcessMemory.argtypes=[w.HANDLE,C.c_void_p,C.c_void_p,C.c_size_t,C.c_void_p]
for f in (k.SuspendThread,k.ResumeThread): f.argtypes=[w.HANDLE]
k.GetThreadContext.argtypes=[w.HANDLE,C.c_void_p]
hp=k.OpenProcess(0x410,False,pid); got=[]
s=frida.attach(pid); c=s.create_script('globalThis.LIGHT=true;\n'+pathlib.Path('probe.js').read_text('utf8'))
c.on('message',lambda m,_:got.append(m['payload']) if m['type']=='send' and m['payload']['type']=='switch' else None); c.load(); x=c.exports_sync
time.sleep(.5); I=x.info(); base=int(I['base'],16); ui=int(I['ui'],16); ht=k.OpenThread(0x1A,False,I['tid'])
raw=C.create_string_buffer(1232+16); ctx=(C.addressof(raw)+15)&~15; STK=4<<20; sb=C.create_string_buffer(STK); st=C.create_string_buffer(1)
class MBI(C.Structure): _fields_=[('b',C.c_uint64),('ab',C.c_uint64),('ap',w.DWORD),('pi',w.DWORD),('sz',C.c_uint64),('st',w.DWORD),('pr',w.DWORD),('ty',w.DWORD),('_',w.DWORD)]
k.VirtualQueryEx.argtypes=[w.HANDLE,C.c_void_p,C.c_void_p,C.c_size_t]; top=0
S=[]; active=False; stop=False
def sampler():
    global top
    while not stop:
        if not active: time.sleep(.001); continue
        t=time.perf_counter(); C.memmove(ctx+0x30,struct.pack('<I',0x100003),4)
        if k.SuspendThread(ht)==0xFFFFFFFF: break
        try:
            ok=k.GetThreadContext(ht,ctx); regs=struct.unpack('<17Q',C.string_at(ctx+0x78,136)); n=C.c_size_t(0)
            if not top:
                mb=MBI(); k.VirtualQueryEx(hp,regs[4],C.byref(mb),C.sizeof(mb)); top=mb.b+mb.sz
            k.ReadProcessMemory(hp,regs[4],sb,min(STK,top-regs[4]),C.byref(n))
            k.ReadProcessMemory(hp,ui+0x2db4,st,1,None)
        finally: k.ResumeThread(ht)
        if ok and n.value: S.append((t,regs,sb.raw[:n.value],st.raw[0]))
        time.sleep(.0005)
def unwind(regs,mem):
    r=list(regs[:16]); rip=regs[16]; sp0=r[4]; out=[]
    q=lambda a: struct.unpack_from('<Q',mem,a-sp0)[0] if 0<=a-sp0<=len(mem)-8 else None
    for _ in range(300):
        a=rip-base; i=bisect.bisect_right(R.starts,a)-1 if 0<a<len(R.img) else -1
        if i<0 or a>=R.ends[i]:      # leaf, other module or Frida trampoline: scan for the next plausible return address
            p=r[4]
            while True:
                v=q(p); p+=8
                if v is None: return out
                b=v-base
                if R.tv<b<R.tv+R.ts and (R.img[b-5]==0xE8 or R.img[b-2]==0xFF or R.img[b-3]==0xFF or R.img[b-6]==0xFF) and R.func(b): rip=v; r[4]=p; break
            continue
        out.append(R.func(a)[0]); s_,e_,u=map(int,R.pd[i]); off=a-s_; fp=None
        while True:
            fl=R.img[u]>>3; cnt=R.img[u+2]; fr=R.img[u+3]; j=0; sp=r[4]
            if fr&15 and off>=R.img[u+1]: r[4]=r[fr&15]-(fr>>4)*16
            while j<cnt:
                co=R.img[u+4+2*j]; op=R.img[u+5+2*j]; o,inf=op&15,op>>4; do=off>=co; W=lambda n:struct.unpack_from('<H',R.img,u+4+2*(j+n))[0]
                if o==0:
                    if do:
                        v=q(r[4]); 
                        if v is None: return out
                        r[inf]=v; r[4]+=8
                    j+=1
                elif o==1:
                    sz=W(1)*8 if inf==0 else W(1)|W(2)<<16; r[4]+=sz if do else 0; j+=2 if inf==0 else 3
                elif o==2: r[4]+=inf*8+8 if do else 0; j+=1
                elif o==3: j+=1
                elif o==4:
                    if do:
                        v=q(r[4]+W(1)*8); r[inf]=v if v is not None else r[inf]
                    j+=2
                elif o==5: j+=3
                elif o in(6,8): j+=2
                elif o==9: j+=3
                else: j+=1
            if fl&4: o2=u+4+((cnt+1)&~1)*2; u=struct.unpack_from('<I',R.img,o2+8)[0]; off=1<<30; continue
            break
        v=q(r[4])
        if v is None: return out
        rip=v; r[4]+=8
    return out
def sw(rec):
    global active
    n=len(got); active=rec; m=len(S); x.go(3 if x.status()['mode']==0 else 0); e=time.time()+10
    while len(got)==n and time.time()<e: time.sleep(.01)
    active=False; return m,len(S)
T=threading.Thread(target=sampler); T.start(); out=[]
try:
    full='nocache' not in sys.argv; x.cache(full); x.widgets(True); x.quick(True); sw(False); sw(False)
    for i in range(2*N):
        time.sleep(.5); sw(True); time.sleep(.02)
        out.append({'to':got[-1]['to'],'frames':got[-1]['frames'][:6],'s':[(round(q[0]*1000,2),q[3],unwind(q[1],q[2])) for q in S]}); S.clear()
finally: stop=True; T.join(); s.detach()
pathlib.Path('results/profile-'+('full' if full else 'nocache')+'.json').write_text(json.dumps(out)); print([(o['to'],len(o['s']),o['frames'][:4]) for o in out])

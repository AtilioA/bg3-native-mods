"""Memory per kept style set: build and keep several, fit the slope of private bytes. Usage: memory.py PID ROUNDS"""
import sys,time,frida,pathlib,ctypes as C,json,numpy as np
from ctypes import wintypes as w
pid=int(sys.argv[1]); N=int(sys.argv[2]); here=pathlib.Path(__file__).parent; got=[]
class PMC(C.Structure): _fields_=[('cb',w.DWORD),('pf',w.DWORD)]+[(f'x{i}',C.c_size_t) for i in range(9)]
k=C.WinDLL('kernel32'); k.OpenProcess.restype=w.HANDLE; k.K32GetProcessMemoryInfo.argtypes=[w.HANDLE,C.c_void_p,w.DWORD]; h=k.OpenProcess(0x1000,False,pid)
def priv():
    v=[]
    for _ in range(5): p=PMC(); p.cb=C.sizeof(p); k.K32GetProcessMemoryInfo(h,C.byref(p),p.cb); v.append(p.x8/1048576); time.sleep(.08)
    return float(np.median(v))
s=frida.attach(pid); c=s.create_script('globalThis.LIGHT=1;'+(here/'probe.js').read_text('utf8'))
c.on('message',lambda m,_: got.append(m['payload']) if m.get('payload',{}).get('type')=='switch' else print('  ',(m.get('payload') or {'m':m})['m'],flush=True)); c.load(); x=c.exports_sync; time.sleep(.5)
def sw():
    n=len(got); x.go(3 if x.status()['mode']==0 else 0); e=time.time()+10
    while len(got)==n and time.time()<e: time.sleep(.02)
    assert len(got)>n; time.sleep(.35)
try:
    x.quick(True); st=x.status(); print(st); assert st['reload']==0 and st['init']==5
    v=[]
    for _ in range(6): sw(); v.append(priv())          # nothing kept: baseline noise
    print('nothing kept  ',[round(a,1) for a in v])
    x.cache(True); sw(); sw(); M=[(x.distinct(),priv())]
    for _ in range(N):
        x.aside(); sw(); x.aside(); sw(); M.append((x.distinct(),priv()))
    print('kept sets, MB ',[(a,round(b,1)) for a,b in M]); a=np.array(M); f=np.polyfit(a[:,0],a[:,1],1); print('slope %.1f MB per set, residual max %.1f'%(f[0],abs(np.polyval(f,a[:,0])-a[:,1]).max()))
    x.cache(False); x.aside(); x.free_aside(); time.sleep(2); print('after freeing',round(priv(),1)); sw(); sw(); print('after 2 more  ',round(priv(),1),x.status())
finally: s.detach()

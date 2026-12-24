import json,frida,sys,time,ctypes,pathlib
from ctypes import wintypes as w
from PIL import Image,ImageChops
import numpy as np
u=ctypes.windll.user32; g=ctypes.windll.gdi32; u.SetProcessDPIAware()
for f in (u.GetDC,g.CreateCompatibleDC,g.CreateCompatibleBitmap,g.SelectObject): f.restype=ctypes.c_void_p
pid=int(sys.argv[1]); H=[]
@ctypes.WINFUNCTYPE(ctypes.c_bool,w.HWND,w.LPARAM)
def cb(h,_):
    p=w.DWORD(); u.GetWindowThreadProcessId(h,ctypes.byref(p)); b=ctypes.create_unicode_buffer(99); u.GetWindowTextW(h,b,99)
    if p.value==pid and u.IsWindowVisible(h) and b.value.startswith("Baldur's Gate 3 ("): H.append(h)
    return True
u.EnumWindows(cb,0); h=H[0]
def shot(name):
    r=w.RECT(); u.GetClientRect(h,ctypes.byref(r)); W,Hh=r.right,r.bottom
    dc=u.GetDC(None); m=g.CreateCompatibleDC(ctypes.c_void_p(dc)); b=g.CreateCompatibleBitmap(ctypes.c_void_p(dc),W,Hh); g.SelectObject(ctypes.c_void_p(m),ctypes.c_void_p(b))
    u.PrintWindow(h,ctypes.c_void_p(m),3)
    class BI(ctypes.Structure): _fields_=[('s',w.DWORD),('w',w.LONG),('h',w.LONG),('p',w.WORD),('b',w.WORD),('c',w.DWORD),('i',w.DWORD),('x',w.LONG),('y',w.LONG),('u',w.DWORD),('v',w.DWORD)]
    bi=BI(40,W,-Hh,1,32,0,0,0,0,0,0); buf=ctypes.create_string_buffer(W*Hh*4)
    g.GetDIBits(ctypes.c_void_p(m),ctypes.c_void_p(b),0,Hh,buf,ctypes.byref(bi),0)
    g.DeleteObject(ctypes.c_void_p(b)); g.DeleteDC(ctypes.c_void_p(m)); u.ReleaseDC(None,ctypes.c_void_p(dc))
    im=Image.frombuffer('RGB',(W,Hh),buf.raw,'raw','BGRX',0,1).copy(); im.save(name+'.png'); return im
PLAN=(('fill',2),('hit',2)) if 'quick' in sys.argv else (('plain',0),('plain2',0),('fill',2),('hit',2),('hit2',2)) if 'widgets' in sys.argv else (('warm',0),('plain',0),('plain2',0),('fill',1),('hit',1),('hit2',1))
got=[]
s=frida.attach(pid); c=s.create_script(pathlib.Path('probe.js').read_text('utf8'))
c.on('message',lambda m,_: got.append(m['payload']) if m['type']=='send' and m['payload']['type']=='switch' else print(m)); c.load(); x=c.exports_sync
def sw():
    n=len(got); x.go(3 if x.status()['mode']==0 else 0); e=time.time()+10
    while len(got)==n and time.time()<e: time.sleep(.05)
    assert len(got)>n; time.sleep(1.5); return got[-1]['hit']
try:
    time.sleep(.5); im={}
    pre=sys.argv[2]+'-' if len(sys.argv)>2 else ''
    assert x.status()['mode']==0,'start in keyboard mode'
    for tag,on in PLAN:
        x.cache(on>0); x.widgets(on>1)
        for m in ('pad','kbm'):
            sw(); im[tag,m]=shot(f'results/{pre}{tag}-{m}'); p=got[-1]
            fr=sorted((f[1] for f in p['frames']),reverse=True)[:4]
            print(f"{tag:6} {m} hit={p['hit']} rebuild={p['f']['rebuild']:.0f} restore={p['f'].get('restoreState',0):.0f} parse={p['parse']:.0f} worst={fr} slow_sum={sum(f for f in fr if f>40):.0f}",flush=True)
    json.dump(got,open(f'results/{pre}switches.json','w'),indent=1)
    if 'quick' not in sys.argv:
     for m in ('pad','kbm'):
        for t in ('plain2','hit','hit2'):
            d=np.asarray(ImageChops.difference(im['plain',m],im[t,m])).max(2); print(m,'plain vs',t,'pixels differing >24: %.2f%%'%(100*(d>24).mean()))
finally: s.detach()

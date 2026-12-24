"""Switch with the game menu open/closed. Usage: menu.py PID [noverbose]. Opens it by posting Escape to the game window."""
import sys,time,frida,pathlib,ctypes
here=pathlib.Path(__file__).parent
exec((here/'shots.py').read_text('utf8').split('PLAN=(')[0])
got=[]; s=frida.attach(pid); c=s.create_script(('' if 'noverbose' in sys.argv else 'globalThis.VERBOSE=1;')+(here/'probe.js').read_text('utf8'))
c.on('message',lambda m,_: got.append(m['payload']) if m.get('payload',{}).get('type')=='switch' else print('  ',(m.get('payload') or {'m':m.get('stack') or m})['m'],flush=True)); c.load(); x=c.exports_sync; time.sleep(.5); x.cache(True); x.widgets(True); x.quick(True)
def esc():
    u.PostMessageW(ctypes.c_void_p(h),0x100,0x1B,0x00010001); time.sleep(.08); u.PostMessageW(ctypes.c_void_p(h),0x101,0x1B,0xC0010001); time.sleep(1.2)
def sw(wait=.6):
    n=len(got); m=x.status()['mode']; x.go(3 if m==0 else 0); e=time.time()+10
    while len(got)==n and time.time()<e: time.sleep(.02)
    print('PAD' if m==0 else 'KBM','ok' if len(got)>n else 'STUCK',[f[1] for f in got[-1]['frames'] if f[1]>40],flush=True); time.sleep(wait)
if x.status()['mode']!=0: sw()
sw(); sw(); print('-- open menu'); esc(); shot('results/menu-open')
for _ in range(4): sw()
shot('results/menu-reused')
print('-- close menu'); esc(); shot('results/menu-closed')
for _ in range(4): sw()
print('-- open/switch/close mixed')
for i in range(6): esc(); sw(.1); sw(.1); sw(.1); sw(.1)
shot('results/menu-end'); print('faults',(here/'results/fault.txt').exists()); s.detach()

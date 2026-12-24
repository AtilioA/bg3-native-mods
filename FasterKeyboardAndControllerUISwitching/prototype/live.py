"""Do reused pages show changes made while hidden, and survive a save load? Usage: live.py PID SAVE_FOLDER (nothing is saved)"""
import sys,time,frida,pathlib,json
here=pathlib.Path(__file__).parent; SAVE=sys.argv[2]
exec((here/'shots.py').read_text('utf8').split('PLAN=(')[0])
import game
got=[]; s=frida.attach(pid); c=s.create_script((here/'probe.js').read_text('utf8'))
c.on('message',lambda m,_: got.append(m['payload']) if m.get('payload',{}).get('type')=='switch' else print('  ',(m.get('payload') or m).get('m',m),flush=True)); c.load(); x=c.exports_sync; time.sleep(.5); x.cache(True); x.widgets(True); x.quick(True)
def to(mode,name=None):
    if x.status()['mode']!=mode:
        n=len(got); x.go(3 if mode else 0); e=time.time()+10
        while len(got)==n and time.time()<e: time.sleep(.03)
        assert len(got)>n; print(name,'hit',got[-1]['hit'],[f[1] for f in got[-1]['frames'] if f[1]>40],flush=True)
    time.sleep(1.2)
    if name: shot('results/live-'+name)
if 'loadonly' in sys.argv: to(0); to(1); to(0)
else:
  to(0); to(1); to(0,'kbm-before'); to(1,'pad-before')
  print(game.evaluate('server',"(function() local h=Osi.GetHostCharacter(); Osi.SetHitpointsPercentage(h,40); Osi.ApplyStatus(h,'BLESS',60,1,h); return Osi.GetHitpoints(h) end)()")); time.sleep(1)
  to(0,'kbm-after'); to(1,'pad-after'); to(0)
t=time.time(); print(game.load(pathlib.Path.home()/"AppData/Local/Larian Studios/Baldur's Gate 3/PlayerProfiles/Public/Savegames/Story",SAVE,None,150)['outcome'],round(time.time()-t),'s',flush=True); time.sleep(4)
print(x.status()); to(1,'pad-reloaded'); to(0,'kbm-reloaded'); to(1); to(0,'kbm-reloaded2')
print('faults',(here/'results/fault.txt').exists()); s.detach()

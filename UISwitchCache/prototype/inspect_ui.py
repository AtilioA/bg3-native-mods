"""Dump the HUD widget state after a plain and after a page-reuse switch, then restore the HUD. Usage: inspect_ui.py PID"""
import frida,sys,time,pathlib,os,json
import game
LUA='''(function() local out={} local r=Ext.UI.GetRoot() local function g(o,k) local ok,v=pcall(function() return o[k] end) return ok and tostring(v) or "ERR" end
local function walk(o,d,p) local n=g(o,"VisualChildrenCount") n=tonumber(n) or 0
 local ty=tostring(o.Type or g(o,"Type")) local nm=g(o,"Name")
 if d<=4 then out[#out+1]=string.rep(" ",d)..nm.."|"..ty.."|vis="..g(o,"Visibility").."/"..g(o,"IsVisible").."|op="..g(o,"Opacity").."|w="..g(o,"ActualWidth").."|kids="..n.."|dc="..(g(o,"DataContext")=="nil" and "nil" or "set").."|st="..g(o,"State").."|en="..g(o,"IsEnabled") end
 if d<4 then for i=1,n do local ok,c=pcall(function() return o:VisualChild(i) end) if ok and c then walk(c,d+1) end end end end
 walk(r,0) return table.concat(out,"\\n") end)()'''
pid=int(sys.argv[1]); got=[]
s=frida.attach(pid); c=s.create_script(pathlib.Path('probe.js').read_text('utf8'))
c.on('message',lambda m,_: got.append(m['payload']) if m['type']=='send' and m['payload']['type']=='switch' else print(m.get('payload',m).get('m',m))); c.load(); x=c.exports_sync
def sw():
    n=len(got); x.go(3 if x.status()['mode']==0 else 0); e=time.time()+8
    while len(got)==n and time.time()<e: time.sleep(.05)
    time.sleep(1)
def dump(n):
    ok,v=game.evaluate('client',LUA); pathlib.Path(f'results/ui-{n}.txt').write_text(str(v),'utf8'); print(n,ok,len(str(v)))
try:
    time.sleep(.5); sw(); sw(); dump('plain'); x.cache(True); x.widgets(True)
    for _ in range(4): sw()
    dump('reuse')
finally:
    x.cache(False); x.widgets(False); sw(); sw(); print('restored, mode',x.status()['mode']); s.detach()

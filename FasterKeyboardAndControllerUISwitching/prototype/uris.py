import frida,sys,time,pathlib,collections
s=frida.attach(int(sys.argv[1])); c=s.create_script(pathlib.Path('probe.js').read_text('utf8')); got=[]
c.on('message',lambda m,_:got.append(m['payload']) if m['payload']['type']=='switch' else 0); c.load(); x=c.exports_sync; time.sleep(.5); x.widgets(True); x.quick(True)
for d in (3,0,3,0):
    n=len(got); x.go(d)
    while len(got)==n: time.sleep(.05)
g=got[2]; print({k:round(v) for k,v in g['f'].items()},'parse',round(g['parse']),'repeat own',round(sum(a[3]*(a[1]-1)/a[1] for a in g['x'])))
for a in g['x'][:26]: print(a)
s.detach()

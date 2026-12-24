# drop inlined ls::String free noise and declarations
import re,sys
t=open(sys.argv[1]).read()
for f in t.split('==== ')[1:]:
    if len(sys.argv)>2 and f.split()[0] not in sys.argv[2:]: continue
    L=f.split('\n'); print('====',L[0],len(L))
    for l in L[1:]:
        if re.match(r'^  (undefined|int|uint|longlong|ulonglong|char|byte|bool|code|short|ushort|float|undefined\d)\b[^=();]*(\[[^=]*)?;$',l) or not l.strip(): continue
        if re.search(r'CriticalSection|DAT_14604c344|free\(|0xb3[08]|FUN_144175|FUN_144189370|14418aaf0|OutputDebug|plVar\d\[[124]\]|FUN_140782110',l): continue
        print(l)

"""Shareable speed-up chart. Figures: NOTES.md (in-world; sum of frames over 40 ms per switch)."""
import matplotlib; matplotlib.use('Agg'); import matplotlib.pyplot as plt
plt.rcParams['font.family']=['Segoe UI','DejaVu Sans']
BG,FG,MU,OLD,NEW='#14161b','#f2efe8','#9a9ca5','#5b606e','#e0a84a'
rows=[('First switch to gamepad','after starting the game',2438,811),('First switch back to keyboard','',1030,146),
      ('Every later switch to gamepad','',998,149),('Every later switch to keyboard','',1094,152)]
f=plt.figure(figsize=(12,8.4),dpi=160,facecolor=BG); a=f.add_axes([.31,.13,.60,.66],facecolor=BG)
for i,(t,s,o,n) in enumerate(rows):
    y=-i*1.25; a.barh(y+.21,o,.36,color=OLD); a.barh(y-.21,n,.36,color=NEW)
    a.text(o+25,y+.21,f'{o/1000:.2f} s',va='center',color=MU,fontsize=14); a.text(n+25,y-.21,f'{n/1000:.2f} s',va='center',color=FG,fontsize=15,weight='bold')
    a.text(n+290,y-.21,f'{o/n:.0f}× faster',va='center',color=NEW,fontsize=14,weight='bold')
    a.text(-45,y+(.13 if s else 0),t,ha='right',va='center',color=FG,fontsize=14.5)
    if s: a.text(-45,y-.17,s,ha='right',va='center',color=MU,fontsize=11.5)
a.set_xlim(0,2750); a.set_ylim(-4.35,.6); a.axis('off')
f.text(.045,.925,"Baldur's Gate 3: switching between keyboard and gamepad UI",color=FG,fontsize=21,weight='bold')
f.text(.045,.878,'Time the game stutters per switch, in-world. Shorter is better.',color=MU,fontsize=14)
f.patches.extend([plt.Rectangle((.045,.818),.016,.02,transform=f.transFigure,color=OLD),plt.Rectangle((.145,.818),.016,.02,transform=f.transFigure,color=NEW)])
f.text(.068,.82,'Vanilla',color=FG,fontsize=13); f.text(.168,.82,'With the fix (prototype)',color=FG,fontsize=13)
f.text(.045,.045,'Sum of frames longer than 40 ms per switch. One PC, one save, several UI mods installed. First switches: single runs.\nLater switches with the fix: median of 10 each way. No work is added to loading screens.',color=MU,fontsize=10.5,linespacing=1.5)
f.savefig('results/bg3-ui-switch-speedup.png',facecolor=BG)

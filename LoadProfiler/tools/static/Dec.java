import ghidra.app.script.GhidraScript; import ghidra.app.decompiler.*; import ghidra.program.model.address.*; import ghidra.program.model.listing.*; import java.io.*;
public class Dec extends GhidraScript { public void run() throws Exception { String[] a=getScriptArgs(); PrintWriter w=new PrintWriter(a[0]);
 DecompInterface d=new DecompInterface(); DecompileOptions o=new DecompileOptions(); d.setOptions(o); d.openProgram(currentProgram);
 for(int i=1;i<a.length;i++){ Address x=currentProgram.getImageBase().add(Long.parseLong(a[i],16)); disassemble(x); Function f=getFunctionAt(x); if(f==null) f=createFunction(x,null);
  if(f==null){w.println("==== FAIL "+a[i]);continue;} DecompileResults r=d.decompileFunction(f,180,monitor); w.println("==== "+a[i]); w.println(r.decompileCompleted()?r.getDecompiledFunction().getC():r.getErrorMessage()); w.flush(); } w.close(); } }

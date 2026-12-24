use std::{ffi::*,sync::{Arc,atomic::{AtomicUsize,Ordering::*}},time::Instant,collections::HashMap,cell::RefCell};
#[link(name="kernel32")] unsafe extern "system"{fn LoadLibraryExA(n:*const u8,h:usize,f:u32)->usize;fn LoadLibraryA(n:*const u8)->usize;fn GetProcAddress(m:usize,n:*const u8)->usize;fn VirtualProtect(a:usize,s:usize,p:u32,o:*mut u32)->i32;}
unsafe extern "C"{fn calloc(n:usize,s:usize)->*mut u8;fn free(p:*mut u8);fn realloc(p:*mut u8,s:usize)->*mut u8;}
unsafe fn r<T:Copy>(a:usize)->T{unsafe{std::ptr::read_unaligned(a as *const T)}}
unsafe fn w<T>(a:usize,v:T){unsafe{std::ptr::write_unaligned(a as *mut T,v)}}
thread_local!{static MINE:std::cell::Cell<(usize,usize)>=const{std::cell::Cell::new((0,0))};static LOG:RefCell<Option<Vec<(usize,usize)>>>=const{RefCell::new(None)};}
extern "C" fn al(_:usize,s:usize)->*mut u8{let p=unsafe{calloc(1,s.max(1))};LOG.with(|l|if let Some(v)=l.borrow_mut().as_mut(){v.push((p as usize,s))});p}
extern "C" fn re(_:usize,p:*mut u8,s:usize)->*mut u8{LOG.with(|l|{let mut b=l.borrow_mut();if let Some(v)=b.as_mut(){ // tracked: never move content silently
  let old=v.iter().rposition(|e|e.0==p as usize).map(|i|v[i].1).unwrap_or(0);let q=unsafe{calloc(1,s.max(1))};unsafe{std::ptr::copy_nonoverlapping(p,q,old.min(s))};v.push((q as usize,s));q}else{unsafe{realloc(p,s)}}})}
extern "C" fn fr(_:usize,p:*mut u8){LOG.with(|l|{if l.borrow().is_none(){unsafe{free(p)}}})}
#[repr(C)] struct Stream{vt:*const [usize;16],rc:usize,data:*const u8,len:usize,pos:usize}
extern "system" fn pos(s:&Stream)->u32{s.pos as u32} extern "system" fn len(s:&Stream)->u32{s.len as u32}
extern "system" fn read(s:&mut Stream,b:*mut u8,n:u32)->u32{let n=(n as usize).min(s.len-s.pos);unsafe{std::ptr::copy_nonoverlapping(s.data.add(s.pos),b,n)};s.pos+=n;n as u32}
extern "system" fn bad(){eprintln!("unexpected stream call");std::process::exit(9)}
#[derive(Clone,Copy)] struct G{b:usize,tls:usize,raw:(usize,usize),vt:usize}
#[link(name="kernel32")] unsafe extern "system"{fn GetProcessHeap()->usize;fn HeapSize(h:usize,f:u32,p:usize)->usize;}
unsafe fn tls(g:&G,fresh:bool){unsafe{
  let mut m=MINE.get();if m.0==0{let arr:usize;std::arch::asm!("mov {},gs:[0x58]",out(reg)arr);let h=HeapSize(GetProcessHeap(),0,arr-16);let k=if h==usize::MAX{4}else{(h-16)/8};let n=calloc(256,8)as usize;for i in 0..k.min(90){w(n+i*8,r::<usize>(arr+i*8));}m=(n,arr);std::arch::asm!("mov gs:[0x58],{}",in(reg)n);MINE.set(m);}
  if fresh||r::<usize>(m.0+8*g.tls)==0{let blk=(calloc(1,g.raw.1+0x2040)as usize+63)&!63;std::ptr::copy_nonoverlapping(g.raw.0 as *const u8,blk as *mut u8,g.raw.1);w(m.0+8*g.tls,blk);}}}
unsafe fn untls(){unsafe{let m=MINE.get();if m.0!=0{std::arch::asm!("mov gs:[0x58],{}",in(reg)m.1);MINE.set((0,0));}}}
unsafe fn parse(g:&G,data:&[u8],keep:bool)->(usize,usize){unsafe{
  let ctor:extern "system" fn(usize,usize,u8)->usize=std::mem::transmute(g.b+0x476b8d0);let go:extern "system" fn(usize,*mut Stream)=std::mem::transmute(g.b+0x476bd80);let dtor:extern "system" fn(usize)=std::mem::transmute(g.b+0x476b7a0);
  let p=calloc(1,0x200) as usize;let uri=calloc(1,0x400) as usize;let mut s=Stream{vt:g.vt as *const _,rc:1,data:data.as_ptr(),len:data.len(),pos:0};
  ctor(p,uri,1);go(p,&mut s);let root=r::<usize>(p+8);if !keep{dtor(p);free(p as *mut u8);free(uri as *mut u8);}(p,root)}}
fn canon(g:&G,p:usize,log:&[(usize,usize)])->Vec<u64>{
  let mut v:Vec<(usize,usize)>=log.to_vec();v.push((p,0x128));v.sort();let own=|a:usize|{let i=v.partition_point(|e|e.0<=a);(i>0&&a<v[i-1].0+v[i-1].1).then(||v[i-1])};
  let num:HashMap<usize,u64>=log.iter().enumerate().map(|(i,e)|(e.0,i as u64+1)).collect();let mut out=vec![];
  for &(a,n) in std::iter::once(&(p,0x128)).chain(log){let mut o=0;while o+8<=n{let x:usize=unsafe{r(a+o)};out.push(if a==p&&(o==0||o==0x38){0}else if let Some(e)=own(x){(num.get(&e.0).copied().unwrap_or(0)<<20|(x-e.0)as u64)^0xAAAA<<48}else if x>=g.b&&x<g.b+0x6600000{(x-g.b)as u64^0x5555<<48}else{x as u64});o+=8;}}out}
fn main(){unsafe{
  let a:Vec<String>=std::env::args().collect();let b=LoadLibraryExA(format!("{}\0",a[1]).as_ptr(),0,1);assert!(b!=0,"map failed");let nt=b+r::<u32>(b+0x3c)as usize;let dir=|i:usize|b+r::<u32>(nt+24+112+i*8)as usize;
  let mut o=0u32;let mut d=dir(1);while r::<u32>(d+12)!=0{let name=b+r::<u32>(d+12)as usize;let s=CStr::from_ptr(name as *const i8).to_str().unwrap().to_lowercase();
    if s.starts_with("kernel32")||s.starts_with("vcruntime")||s.starts_with("api-ms-win-crt"){let m=LoadLibraryA(name as *const u8);let(mut l,mut t)=(b+r::<u32>(d)as usize,b+r::<u32>(d+16)as usize);while r::<usize>(l)!=0{let n:usize=r(l);let f=GetProcAddress(m,if n>>63==1{(n&0xffff)as *const u8}else{(b+n+2)as *const u8});VirtualProtect(t,8,4,&mut o);w(t,f);l+=8;t+=8;}}d+=20;}
  let t=dir(9);let raw=(r::<usize>(t),r::<usize>(t+8)-r::<usize>(t));w(r::<usize>(t+16),100u32);
  w(b+0x5eacfd0,0usize);w(b+0x5eacff8,0usize);w(b+0x5eacf80,al as usize);w(b+0x5eacf88,re as usize);w(b+0x5eacf90,fr as usize);
  let mut vt=[bad as usize;16];vt[6]=pos as usize;vt[7]=len as usize;vt[8]=read as usize;let g=G{b,tls:100,raw,vt:Box::leak(Box::new(vt)) as *const _ as usize};
  let files:Arc<Vec<(String,Vec<u8>)>>=Arc::new(std::fs::read_to_string(&a[2]).unwrap().lines().map(|f|(f.to_string(),std::fs::read(f).unwrap())).collect());
  let bytes:usize=files.iter().map(|f|f.1.len()).sum();
  let check=move|f:&(String,Vec<u8>)|{tls(&g,true);LOG.with(|l|*l.borrow_mut()=Some(vec![]));let(p,root)=parse(&g,&f.1,true);let log=LOG.with(|l|l.borrow_mut().take().unwrap());let c=canon(&g,p,&log);let shape:Vec<usize>=log.iter().map(|e|e.1).collect();for e in &log{free(e.0 as *mut u8)}free(p as *mut u8);(root!=0,shape,c)};
  tls(&g,true);for f in files.iter(){parse(&g,&f.1,false);}
  if a.len()<4{
  let mut want:Vec<_>=files.iter().map(check).collect();let mut mask:Vec<Vec<bool>>=want.iter().map(|x|vec![true;x.2.len()]).collect();let mut shapes=true;
  let runs:Vec<Vec<_>>=(0..4).map(|k|std::thread::spawn({let f=files.clone();move||{let v:Vec<_>=f.iter().map(check).collect();untls();let _=k;v}}).join().unwrap()).collect(); // one thread at a time
  for run in &runs{for(i,x) in run.iter().enumerate(){shapes&=x.1==want[i].1&&x.0;if x.2.len()==want[i].2.len(){for k in 0..x.2.len(){mask[i][k]&=x.2[k]==want[i].2[k];}}}}
  let(tot,ok)=(mask.iter().map(|m|m.len()).sum::<usize>(),mask.iter().flatten().filter(|x|**x).count());
  println!("{} files, {bytes} bytes; all parsed with same allocations when run one at a time: {shapes}; {:.2}% of {tot} words repeat",files.len(),ok as f64*100./tot as f64);want.shrink_to_fit();
  let want=Arc::new((want,mask));let st:Arc<[AtomicUsize;3]>=Arc::new([const{AtomicUsize::new(0)};3]);let t=Instant::now();
  let hs:Vec<_>=(0..8).map(|k|{let(f,wn,s)=(files.clone(),want.clone(),st.clone());std::thread::spawn(move||{let mut n=k*11;while t.elapsed().as_secs()<20{let j=(n*7+k)%f.len();n+=1;let c=check(&f[j]);s[0].fetch_add(1,Relaxed);if c.1!=wn.0[j].1||!c.0{s[1].fetch_add(1,Relaxed);}else if c.2.iter().zip(&wn.0[j].2).zip(&wn.1[j]).any(|((a,b),m)|*m&&a!=b){s[2].fetch_add(1,Relaxed);}}untls();})}).collect();for h in hs{h.join().unwrap();}
  println!("8 threads at once: {} documents, different allocations {}, different content {}",st[0].load(Relaxed),st[1].load(Relaxed),st[2].load(Relaxed));std::process::exit(0)}
  for n in [1usize,2,4,8]{let mut best=f64::MAX;let mut all=vec![];for _ in 0..15{let next=Arc::new(AtomicUsize::new(0));let bar=Arc::new(std::sync::Barrier::new(n+1));let hs:Vec<_>=(0..n).map(|_|{let(f,x,br)=(files.clone(),next.clone(),bar.clone());std::thread::spawn(move||{tls(&g,false);parse(&g,&f[0].1,false);br.wait();loop{let i=x.fetch_add(1,Relaxed);if i>=f.len(){break}parse(&g,&f[i].1,false);}untls();})}).collect();bar.wait();let s=Instant::now();for h in hs{h.join().unwrap();}let e=s.elapsed().as_secs_f64()*1e3;best=best.min(e);all.push(e);}all.sort_by(f64::total_cmp);println!("{n} thread(s): median {:.1} ms, best {best:.1}",all[7]);}
  std::process::exit(0)}}

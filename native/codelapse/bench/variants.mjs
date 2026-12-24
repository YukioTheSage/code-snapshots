// node variants.mjs dir files runs  < variants JSON in argv[5]: {name:{bin,env}|{git:true}}
import {spawnSync} from 'node:child_process'; import fs from 'node:fs'; import path from 'node:path'; import crypto from 'node:crypto';
const [,, base, filesN, runsN, spec, scen='edited,deleted']=process.argv; const N=+filesN, R=+runsN; const V=JSON.parse(fs.readFileSync(spec,'utf8'));
if(fs.existsSync(base)) throw new Error(base+' exists');
const win=process.platform==='win32';
const content=i=>{const l=[];for(let n=0;n<20+(i%160);n++){const w=crypto.createHash('md5').update(`${i} ${n}`).digest('hex');l.push(`export const v${n} = compute('${w.slice(0,8)}', ${n});`)}return l.join('\n')+'\n'};
const src=Array.from({length:N},(_,i)=>`pkg${i%20}/src/m${i%7}/file${i}.ts`);
const names=Object.keys(V); const home=n=>path.join(base,n.replace(/\W+/g,'-'));
const run=(n,cmd,args,env={})=>{const t=process.hrtime.bigint();const r=spawnSync(cmd,args,{cwd:home(n),encoding:'utf8',maxBuffer:1<<28,env:{...process.env,GIT_AUTHOR_NAME:'r',GIT_AUTHOR_EMAIL:'r@e.x',GIT_COMMITTER_NAME:'r',GIT_COMMITTER_EMAIL:'r@e.x',GIT_CONFIG_GLOBAL:win?'NUL':'/dev/null',GIT_CONFIG_NOSYSTEM:'1',...env}});const ms=Number(process.hrtime.bigint()-t)/1e6;if(r.status!==0)throw new Error(`${n} ${args}: ${r.stdout} ${r.stderr}`);return{ms,out:r.stdout.trim(),err:r.stderr.trim()}};
const save=n=>{const v=V[n];if(v.git){run(n,'git',['add','-A']);run(n,'git',['commit','-q','--allow-empty','-m','x']);return run(n,'git',['rev-parse','HEAD']).out}
 return JSON.parse(run(n,v.bin,['snapshot','create','x','--json']).out).snapshot.id};
const restore=(n,id)=>{const v=V[n];return v.git?run(n,'git',['reset','-q','--hard',id]):run(n,v.bin,['snapshot','restore',id],v.env)};
const digest=n=>{const h=crypto.createHash('sha256');for(const f of src)h.update(fs.readFileSync(path.join(home(n),f)));return h.digest('hex')};
const pause=ms=>Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,ms);
const T={};
try{
 for(const n of names){src.forEach((f,i)=>{const p=path.join(home(n),f);fs.mkdirSync(path.dirname(p),{recursive:true});fs.writeFileSync(p,content(i))});
  if(V[n].git){run(n,'git',['init','-q']);for(const[k,v]of Object.entries({'core.autocrlf':'false','gc.auto':'0','checkout.workers':'0','core.untrackedCache':'true','feature.manyFiles':'true'}))run(n,'git',['config',k,v])}}
 pause(2100); const id={},good={}; for(const n of names){id[n]=save(n);good[n]=digest(n)}
 for(const s of scen.split(',')){T[s]=Object.fromEntries(names.map(n=>[n,[]]));
  for(let r=0;r<R;r++){
   for(const n of names){ if(s==='edited')for(const f of src)fs.appendFileSync(path.join(home(n),f),`// all ${r}\n`); else for(let i=0;i<20;i++)fs.rmSync(path.join(home(n),`pkg${i}`),{recursive:true,maxRetries:5}) }
   pause(2100); names.forEach(save); if(!win)spawnSync('sync'); else pause(1500);
   for(let k=0;k<names.length;k++){const n=names[(k+r)%names.length];if(!win)spawnSync('sync');const x=restore(n,id[n]);T[s][n].push(x.ms);if(x.err&&r===R-1)console.log(s,n,x.err.replace(/\n/g,' | '));if(digest(n)!==good[n])throw new Error(n+' differs')}
   pause(2100); names.forEach(save);
 }}
}finally{fs.rmSync(base,{recursive:true,force:true,maxRetries:5})}
for(const[s,l]of Object.entries(T)){console.log('\n'+s+` (${N} files, ${R} runs) median (min-max) ms`);for(const n of names){const a=l[n].sort((x,y)=>x-y);console.log('  '+n.padEnd(26),a[a.length>>1].toFixed(0).padStart(6),` (${a[0].toFixed(0)}-${a.at(-1).toFixed(0)})`)}}

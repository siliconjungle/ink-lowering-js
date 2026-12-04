import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {performance} from 'node:perf_hooks';
import zlib from 'node:zlib';
const [directory,processIndex,selectedVariant]=process.argv.slice(2),ordinal=Number(processIndex);
const variants=selectedVariant?[selectedVariant]:['baseline','candidate'];
const median=xs=>[...xs].sort((a,b)=>a-b)[Math.floor(xs.length/2)];
const rows=[],artifacts=[];let consumed=0;
for(const width of [2,8,32]){
 const dir=path.join(directory,`width-${width}`),modules={};
 for(const variant of selectedVariant?variants:ordinal%2?['candidate','baseline']:['baseline','candidate']){
  const file=path.join(dir,variant+'.mjs'),bytes=fs.readFileSync(file),start=performance.now();
  modules[variant]=await import(pathToFileURL(file));
  const import_ms=performance.now()-start;
  artifacts.push({width,variant,bytes:bytes.length,gzip_bytes:zlib.gzipSync(bytes,{level:9}).length,brotli_bytes:zlib.brotliCompressSync(bytes,{params:{[zlib.constants.BROTLI_PARAM_QUALITY]:5}}).length,import_ms});
 }
 const baseline=modules.baseline??modules.candidate,candidate=modules.candidate??modules.baseline;
 if(!selectedVariant)assert.deepEqual(candidate.metadata,baseline.metadata,'complete logical metadata');
 for(const oracle of JSON.parse(fs.readFileSync(path.join(dir,'oracles.json'),'utf8'))){
  for(const module of [baseline,candidate]){
   assert.deepEqual(module.call(oracle.name,oracle.args),oracle.expected,'reference trusted call wrapper '+oracle.name);
   assert.deepEqual(module.functions[oracle.name](...oracle.args),oracle.expected,'reference public function '+oracle.name);
  }
 }
 const payload=(key)=>Object.fromEntries([['key',key],...Array.from({length:width},(_,i)=>['f'+i,i+0.25])]);
 const row=(key)=>({child:payload(key),items:[],spare:0});
 for(const size of [1,128,2048]){
  const values=Array.from({length:size},(_,i)=>row(i%101)),single=values[0];
  const cases=[['direct',[single],0],['scanned',[values],values.reduce((s,r)=>(s+r.child.key)>>>0,0)],
   ['projected',[values],values.map(r=>r.child.key)],['inner',[{...single,items:Array.from({length:16},(_,i)=>payload(i))}],120],['narrow',[single],0.25],['whole',[single],single.child],['flat',[single.child],0]];
  for(const [name,args,expected] of cases){
   if(size!==1&&!['scanned','projected'].includes(name))continue;
   for(const boundary of ['functions','call','binary']){
    const f=baseline.metadata.functions.find(f=>f.name===name);
    const values=Object.fromEntries(f.params.map((p,i)=>[p.name,args[i]]));
    const bytes=boundary==='binary'?baseline.valueCodecs[name].arguments.encode(values):null;
    if(bytes)assert.deepEqual(candidate.valueCodecs[name].arguments.encode(values),bytes,'identical checked input bytes');
    const invoke=module=>boundary==='functions'?()=>module.functions[name](...args):boundary==='call'?()=>module.call(name,args):()=>module.callBinary(name,bytes);
    const calls=Object.fromEntries(variants.map(variant=>[variant,invoke(modules[variant])]));
    const expectedBytes=boundary==='binary'?baseline.valueCodecs[name].result.encode(expected):null;
    const check=(variant,result)=>assert.deepEqual(result,boundary==='binary'?expectedBytes:expected);
    for(const [variant,call]of Object.entries(calls)){check(variant,call());for(let i=0;i<(boundary==='functions'?100:8);i++)call();}
    const consume=result=>{if(Array.isArray(result)||ArrayBuffer.isView(result)){let total=0;for(const value of result)total+=value;consumed=(consumed+total)%4294967296;}else if(typeof result==='number')consumed=(consumed+result)%4294967296;else for(const value of Object.values(result))consumed=(consumed+value)%4294967296;};
    let iterations=1;
    for(;;){const start=performance.now();for(let i=0;i<iterations;i++)consume(calls[variants[0]]());if(performance.now()-start>=6||iterations>=8192)break;iterations*=2;}
    const samples=Object.fromEntries(variants.map(variant=>[variant,[]]));
    for(let round=0;round<7;round++){
     for(const variant of selectedVariant?variants:(round+ordinal)%2?['candidate','baseline']:['baseline','candidate']){
      const start=performance.now();for(let i=0;i<iterations;i++)consume(calls[variant]());
      samples[variant].push((performance.now()-start)*1e6/iterations);
     }
    }
    for(const variant of variants)check(variant,calls[variant]());
    rows.push({width,name,size,boundary,iterations,...Object.fromEntries(variants.map(variant=>[variant+'_ns',median(samples[variant])])),samples});
   }
  }
 }
}
process.stdout.write(JSON.stringify({ordinal,rows,artifacts,consumed}));

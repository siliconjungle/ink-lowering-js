// @helper representation
// Representation conversion only. Callers supply values matching metadata.
// Map a List element-wise with a counted loop: Array.from with a mapping
// callback is several times slower. Other iterables keep Array.from.
// The loop is written out once per element class. An engine records the
// storage kind of the arrays each `new Array` site produces, so one shared
// loop would hand float and word lists boxed storage as soon as it had
// mapped a list of records, and every later reader of those lists would
// pay for it. The three bodies are otherwise identical.
const __mapList = (value,f,context) => {
  if(!Array.isArray(value)&&!ArrayBuffer.isView(value))return Array.from(value,item=>f(item,context));
  const n=value.length,out=new Array(n);
  for(let i=0;i<n;i++)out[i]=f(value[i],context);
  return out;
};
const __mapFloats = (value,f,context) => {
  if(!Array.isArray(value)&&!ArrayBuffer.isView(value))return Array.from(value,item=>f(item,context));
  const n=value.length,out=new Array(n);
  for(let i=0;i<n;i++)out[i]=f(value[i],context);
  return out;
};
const __mapWords = (value,f,context) => {
  if(!Array.isArray(value)&&!ArrayBuffer.isView(value))return Array.from(value,item=>f(item,context));
  const n=value.length,out=new Array(n);
  for(let i=0;i<n;i++)out[i]=f(value[i],context);
  return out;
};
const __mapper = kind => kind==='f32'||kind==='f64' ? __mapFloats : kind==='u32'||kind==='i32' ? __mapWords : __mapList;
// Results are converted only where they need it. A result list is the
// kernel's own array unless some element has to change; then the elements
// before it are copied and the rest converted. Lists the kernel holds in
// another carrier are still copied into an Array.
const __keepList = (value,f,context) => {
  if(!Array.isArray(value))return __mapList(value,f,context);
  const n=value.length;let out=null;
  for(let i=0;i<n;i++){
    const x=value[i],y=f(x,context);
    if(out!==null)out[i]=y;
    else if(y!==x){out=new Array(n);for(let j=0;j<i;j++)out[j]=value[j];out[i]=y;}
  }
  return out===null?value:out;
};
const __keepFloats = (value,f,context) => {
  if(!Array.isArray(value))return __mapFloats(value,f,context);
  const n=value.length;let out=null;
  for(let i=0;i<n;i++){
    const x=value[i],y=f(x,context);
    if(out!==null)out[i]=y;
    else if(y!==x){out=new Array(n);for(let j=0;j<i;j++)out[j]=value[j];out[i]=y;}
  }
  return out===null?value:out;
};
// Native F32 lists are almost always plain numbers. Those are converted in
// the loop itself, exactly as the element converter would convert them; any
// other carrier still goes through the element converter.
const __floatsIn = (value,f,context) => {
  if(!Array.isArray(value)&&!ArrayBuffer.isView(value))return Array.from(value,item=>f(item,context));
  const n=value.length,out=new Array(n);
  for(let i=0;i<n;i++){const x=value[i];out[i]=typeof x==='number'?Math.fround(x):f(x,context);}
  return out;
};
const __floatsOut = (value,f,context) => {
  if(!Array.isArray(value)&&!ArrayBuffer.isView(value))return Array.from(value,item=>f(item,context));
  const n=value.length,out=new Array(n);
  for(let i=0;i<n;i++){const x=value[i];let y;out[i]=typeof x==='number'&&Number.isFinite(y=Math.fround(x))?y:f(x,context);}
  return out;
};
// An Array of finite binary32 Numbers is already the public value. The
// difference is zero only for a finite value that rounding leaves alone;
// written as a finiteness test and a comparison the loop runs four times slower.
const __floatsKeep = (value,f,context) => {
  if(!Array.isArray(value))return __floatsOut(value,f,context);
  const n=value.length;let i=0;
  for(;i<n;i++){const x=value[i];if(typeof x!=='number'||Math.fround(x)-x!==0)break;}
  if(i===n)return value;
  const out=new Array(n);
  for(let j=0;j<i;j++)out[j]=value[j];
  for(;i<n;i++){const x=value[i];let y;out[i]=typeof x==='number'&&Number.isFinite(y=Math.fround(x))?y:f(x,context);}
  return out;
};
const __view = new DataView(new ArrayBuffer(4));
const __float = bits => { __view.setUint32(0, bits, true); return __view.getFloat32(0, true); };
const __bits = number => { if(Number.isNaN(number))return 0x7fc00000; __view.setFloat32(0, number, true); return __view.getUint32(0, true); };
// Binary64 uses native Numbers for finite arithmetic and immutable private
// tags only where a NaN's exact payload must survive non-arithmetic operations.
const __doubleView=new DataView(new ArrayBuffer(8));
const __double=bits=>{__doubleView.setBigUint64(0,bits,true);return __doubleView.getFloat64(0,true);};
const __doubleBits=number=>{if(Number.isNaN(number))return 0x7ff8000000000000n;__doubleView.setFloat64(0,number,true);return __doubleView.getBigUint64(0,true);};
const __dfNumber=value=>typeof value==='number'?value:__double(BigInt(value.F64Bits));
const __dfBits=value=>typeof value==='number'?__doubleBits(value):BigInt(value.F64Bits);
const __dfFromBits=bits=>(bits&0x7fffffffffffffffn)>0x7ff0000000000000n?Object.freeze({F64Bits:bits.toString()}):__double(bits);
const __dfInput=value=>typeof value==='number'?value:__dfFromBits(BigInt(value.F64Bits));
const __dfNeg=value=>typeof value==='number'&&!Number.isNaN(value)?-value:__dfFromBits(__dfBits(value)^0x8000000000000000n);
const __dfOutput=value=>{const n=__dfNumber(value);return Number.isFinite(n)?n:{F64Bits:__dfBits(value).toString()};};
const __dfCapture=value=>{
 if(typeof value==='number'&&Number.isFinite(value))return value;
 if(!value||typeof value!=='object'||Object.keys(value).length!==1||!Object.hasOwn(value,'F64Bits'))throw Error('invalid f64');const text=value.F64Bits;
 if(typeof text!=='string'||text.length>20||!/^(0|[1-9][0-9]*)$/.test(text))throw Error('invalid f64');
 const bits=BigInt(text);if(bits>18446744073709551615n)throw Error('invalid F64Bits');return __dfFromBits(bits);
};
// Native binary32 lane for pure modules. Explicit NaN payloads remain tagged;
// arithmetic canonicalizes NaNs just as __bits does in the exact-bit lane.
// Host tags are captured once at a typed read. Only private immutable tags
// may pass through normalization without consulting a host property again.
const __nfTagged = new WeakSet();
const __nfValue = value => typeof value === 'number' ? Math.fround(value) : __nfTagged.has(value) ? value : __nfFromBits(value.F32Bits);
// Number operands have already been normalised at their typed read or producer.
const __nfNumber = value => typeof value === 'number' ? value : __float(value.F32Bits);
const __nfBits = value => typeof value === 'number' ? __bits(value) : value.F32Bits;
// An F32 list every element of which is a number: loops over it may read
// Math.fround(x) and use the values directly. One scan; typed arrays pass.
const __nfPlain = xs => {
  if(ArrayBuffer.isView(xs))return !(xs instanceof DataView);
  for(let i=0;i<xs.length;i++)if(typeof xs[i]!=='number')return false;
  return true;
};
const __nfFromBits = bits => {
  if((bits & 0x7fffffff)<=0x7f800000)return __float(bits);
  const value=Object.freeze({F32Bits:bits});__nfTagged.add(value);return value;
};
const __nfNeg = value => typeof value === 'number' && !Number.isNaN(value) ? -value : __nfFromBits((__nfBits(value) ^ 0x80000000) >>> 0);
const __nfOutput = value => {const n=typeof value==='number'?Math.fround(value):__float(value.F32Bits);return Number.isFinite(n)?n:{F32Bits:__nfBits(value)};};
const __identity = value => value;
// Intern declared conversion schemas once. An invocation owns one WeakMap per
// schema instead of allocating a Map for every converted record/list node.
const __conversionKeys = new Map();
// `keep` selects results that are converted only where they need it: the
// public calls. Destinations and state results are always written as copies.
function __representation(type, output, capture=false, keep=false) {
  const convert=__representationRaw(type,output,capture,keep);
  if(convert===__identity)return convert;
  // Conversion identity is invocation-local: callers may reuse a mutable host
  // object in a later call. Distinct declared schemas have distinct memo keys.
  const schema=(keep?'keep:':output?'out:':capture?'capture:':'in:')+JSON.stringify(type);
  let key=__conversionKeys.get(schema);
  if(!key){key={};__conversionKeys.set(schema,key);}
  if(keep)return (value,context)=>{
    if(!context||!value||typeof value!=='object')return convert(value,context);
    // A result that needs no conversion is returned as it is, so there is
    // nothing to remember about it. The memo starts with the first object of
    // this call that had to be rebuilt; from then on every object is looked
    // up and recorded, which keeps repeated objects shared exactly as before.
    if(context.rebuilt!==true){
      const result=convert(value,context);
      if(result===value)return value;
      context.rebuilt=true;
      let entries=context.get(key);
      if(!entries){entries=new WeakMap();context.set(key,entries);}
      entries.set(value,result);return result;
    }
    let entries=context.get(key);
    if(!entries){entries=new WeakMap();context.set(key,entries);}
    if(entries.has(value))return entries.get(value);
    const result=convert(value,context);
    entries.set(value,result);return result;
  };
  return (value,context)=>{
    if(!context||!value||typeof value!=='object')return convert(value,context);
    let entries=context.get(key);
    if(!entries){entries=new WeakMap();context.set(key,entries);}
    if(entries.has(value))return entries.get(value);
    const result=convert(value,context);
    entries.set(value,result);return result;
  };
}
function __representationRaw(type, output, capture, keep) {
  switch (type.kind) {
    case 'ref': {
      let resolved;
      return (value,context)=>(resolved??=__representation(__namedTypes[type.name],output,capture,keep))(value,context);
    }
    case 'id': return value=>value.toLowerCase();
    case 'int': return output ? value=>({Int:value.toString()}) : value=>BigInt(value && typeof value==='object' ? value.Int : value);
    case 'option': {
      const item=__representation(type.element,output,capture,keep);
      if(item===__identity)return __identity;
      if(keep)return (value,context)=>{
        if(!Object.hasOwn(value,'Some'))return Object.hasOwn(value,'None')&&value.None===null?value:{None:null};
        const some=value.Some,result=item(some,context);return result===some?value:{Some:result};
      };
      return (value,context)=>Object.hasOwn(value,'Some')?{Some:item(value.Some,context)}:{None:null};
    }
    case 'result': {
      const ok=__representation(type.ok,output,capture,keep),err=__representation(type.error,output,capture,keep);
      const key=typeof __sumSpecs==='undefined'?null:__sumKey(type),flat=key!==null&&__sumSpecs.has(key);
      if(flat)return output?(value,context)=>{const v=__sumView(key,value);return Object.hasOwn(v,'Ok')?{Ok:ok(v.Ok,context)}:{Err:err(v.Err,context)};}:(v,context)=>Object.hasOwn(v,'Ok')?__sumMake(key,true,ok(v.Ok,context)):__sumMake(key,false,err(v.Err,context));
      return ok===__identity&&err===__identity?__identity:(value,context)=>Object.hasOwn(value,'Ok')?{Ok:ok(value.Ok,context)}:{Err:err(value.Err,context)};
    }
    case 'f64':return output?__dfOutput:__dfInput;
    case 'f32': if(typeof __nativeF32!=='undefined'&&__nativeF32)return output?__nfOutput:capture?__nfValue:__identity;
      return output ? value => {
      const number = __float(value);
      return Number.isFinite(number) ? number : {F32Bits:value};
    } : value => typeof value === 'number' ? __bits(value) : value.F32Bits;
    case 'list': case 'vector': {
      const element = __representation(type.element, output,capture,keep);
      if(element === __identity) return __identity;
      if(type.element.kind==='f32'&&typeof __nativeF32!=='undefined'&&__nativeF32)
        return keep ? (value,context) => __floatsKeep(value,element,context) : output ? (value,context) => __floatsOut(value,element,context) : (value,context) => __floatsIn(value,element,context);
      if(keep){const kept=type.element.kind==='f32'||type.element.kind==='f64'?__keepFloats:__keepList;return (value,context) => kept(value,element,context);}
      const map = __mapper(type.element.kind);
      return (value,context) => map(value,element,context);
    }
    case 'record': {
      if((typeof __recordElisions!=='undefined'&&__recordElisions.has(type.name))){
        if(!type.fields.length)return ()=>undefined; // lexically unconsumed projected input
        const field=type.fields[0],child=__representation(field.type,output,capture,keep);
        return output?(value,context)=>({[field.name]:child(value,context)}):(value,context)=>child(value[field.name],context);
      }
      const fields = type.fields.map(field => [field.name, __representation(field.type, output,capture,keep)]);
      if(type.input_snapshot!==true&&fields.every(([,convert]) => convert === __identity)) return __identity;
      // A shape the compiler wrote a literal converter for uses it; the result
      // has the same own properties, defined in the same order.
      const shaped = typeof __recordShapes==='undefined' ? undefined : __recordShapes.get(JSON.stringify(type.fields.map(field => field.name))+(type.input_shape===true?'|projected':''));
      if(shaped){
        const converters=fields.map(([,convert]) => convert);
        if(keep&&typeof __nativeF32!=='undefined'&&__nativeF32){
          // 'f' a native F32 field, '-' a field that needs no conversion.
          const mask=type.fields.map((field,i) => field.type.kind==='f32' ? 'f' : converters[i]===__identity ? '-' : 'x').join('');
          const tested=mask.includes('f')&&!mask.includes('x') ? __recordShapes.get(JSON.stringify(type.fields.map(field => field.name))+(type.input_shape===true?'|projected':'')+'|'+mask) : undefined;
          if(tested) return tested(converters);
        }
        return shaped(converters,keep);
      }
      // A result record none of whose fields changes is the kernel's own.
      if(keep) return (value,context) => {
          const converted=new Array(fields.length);let same=true;
          for(let i=0;i<fields.length;i++){const field=value[fields[i][0]];if((converted[i]=fields[i][1](field,context))!==field)same=false;}
          if(same)return value;
          const result={};
          for(let i=0;i<fields.length;i++){
            const name=fields[i][0];
            if(name==='__proto__')Object.defineProperty(result,name,{value:converted[i],writable:true,enumerable:true,configurable:true});
            else result[name]=converted[i];
          }
          return result;
        };
      return (value,context) => {
          const result={};
          for(const [name,convert] of fields){
            const field=convert(value[name],context);
            // Assignment treats __proto__ specially; records require an own
            // ordinary writable data property, as Object.fromEntries supplied.
            if(name==='__proto__')Object.defineProperty(result,name,{value:field,writable:true,enumerable:true,configurable:true});
            else result[name]=field;
          }
          return result;
        };
    }
    default: return __identity;
  }
}
// @helper state-validation
function __stateWord(value){
 if(typeof value==='number'&&!Number.isSafeInteger(value))throw Error('u64 requires an exact integer');
 if(!['bigint','number','string'].includes(typeof value)||typeof value==='string'&&!/^(0|[1-9][0-9]*)$/.test(value))throw Error('invalid u64');
 const n=BigInt(value);if(n<0n||n>18446744073709551615n)throw Error('invalid u64');return n;
}
// Compile the capture traversal once. Each invocation still validates and owns
// every public container; no host value is retained between calls.
const __stateCaptures=new WeakMap();
function __stateCapture(type){
 const prior=__stateCaptures.get(type);if(prior)return prior;
 const capture=__compileStateCapture(type);__stateCaptures.set(type,capture);return capture;
}
function __compileStateCapture(type){
 const limited=copy=>(value,budget={cells:1000000},depth=0)=>{
  if(depth>(budget.maxDepth??64)||--budget.cells<0)throw Error('state input resource limit');
  return copy(value,budget,depth);
 };
 const tagged=(value,tag)=>value&&typeof value==='object'&&!Array.isArray(value)&&Object.keys(value).length===1&&Object.hasOwn(value,tag);
 switch(type.kind){
  case 'ref':{
   // Resolve lazily so recursive schemas compile to recursive validators rather
   // than reverting to descriptor interpretation at every referenced node.
   let resolved;
   return limited((value,budget,depth)=>(resolved??=__stateCapture(__namedTypes[type.name]))(value,budget,depth+1));
  }
  case 'u32':case 'i32':{
   const min=type.kind==='u32'?0:-2147483648,max=type.kind==='u32'?4294967295:2147483647;
   return limited(value=>{if(typeof value!=='number'||!Number.isInteger(value)||value<min||value>max)throw Error('invalid '+type.kind);return value===0?0:value;});
  }
  case 'u64':return limited(__stateWord);
  case 'f64':return limited(__dfCapture);
  case 'bool':return limited(value=>{if(typeof value!=='boolean')throw Error('invalid Bool');return value;});
  case 'unit':return limited(value=>{if(value!==null)throw Error('invalid Unit');return null;});
  case 'string':return limited(value=>{if(typeof value!=='string'||!value.isWellFormed())throw Error('invalid String');return value;});
  case 'enum':return limited(value=>{if(!type.variants.includes(value))throw Error('invalid enum');return value;});
  case 'id':return limited(value=>{if(typeof value!=='string'||! /^[0-9a-fA-F]{32}$/.test(value))throw Error('invalid ID');return value.toLowerCase();});
  case 'list':case 'vector':{
   const item=__stateCapture(type.element),size=type.kind==='vector'?type.size:null;
   return limited((value,budget,depth)=>{
    if(!Array.isArray(value)&&!(ArrayBuffer.isView(value)&&!(value instanceof DataView)))throw Error('invalid list');
    if(size!==null&&value.length!==size)throw Error('invalid vector length');
    const out=new Array(value.length);for(let i=0;i<out.length;i++)out[i]=item(value[i],budget,depth+1);return out;
   });
  }
  case 'record':{
   const fields=type.fields.map(f=>[f.name,__stateCapture(f.type)]);
   if((typeof __recordElisions!=='undefined'&&__recordElisions.has(type.name)))return limited((value,budget,depth)=>{const [name,copy]=fields[0];if(!value||typeof value!=='object'||Array.isArray(value)||!Object.hasOwn(value,name))throw Error('invalid record');return copy(value[name],budget,depth+1);});
   return limited((value,budget,depth)=>{
    if(!value||typeof value!=='object'||Array.isArray(value)||!fields.every(([name])=>Object.hasOwn(value,name)))throw Error('invalid record');
    const out={};for(const [name,copy]of fields){const field=copy(value[name],budget,depth+1);if(name==='__proto__')Object.defineProperty(out,name,{value:field,writable:true,enumerable:true,configurable:true});else out[name]=field;}return out;
   });
  }
  case 'option':{
   const item=__stateCapture(type.element);
   return limited((value,budget,depth)=>{if(tagged(value,'Some'))return {Some:item(value.Some,budget,depth+1)};if(tagged(value,'None')&&value.None===null)return {None:null};throw Error('invalid Option');});
  }
  case 'result':{
   const ok=__stateCapture(type.ok),err=__stateCapture(type.error);
   return limited((value,budget,depth)=>{if(tagged(value,'Ok'))return {Ok:ok(value.Ok,budget,depth+1)};if(tagged(value,'Err'))return {Err:err(value.Err,budget,depth+1)};throw Error('invalid Result');});
  }
  default:return (value,budget,depth)=>__stateInput(value,type,budget,depth);
 }
}
function __stateInput(value,type,budget={cells:1000000},depth=0,maxDepth=budget.maxDepth??64){
  if(depth>maxDepth||--budget.cells<0)throw Error('state input resource limit');
  const input=(v,t)=>__stateInput(v,t,budget,depth+1,maxDepth);
  const integer=(min,max)=>{if(typeof value!=='number'||!Number.isInteger(value)||value<min||value>max)throw Error('invalid '+type.kind);return value===0?0:value;};
  const tagged=tag=>value&&typeof value==='object'&&!Array.isArray(value)&&Object.keys(value).length===1&&Object.hasOwn(value,tag);
  switch(type.kind){
    case 'ref':return input(value,__namedTypes[type.name]);
    case 'u32':return integer(0,4294967295);
    case 'i32':return integer(-2147483648,2147483647);
    case 'u64':return __stateWord(value);
    case 'int':{
      if(typeof value==='bigint')return value;
      if(!tagged('Int')||typeof value.Int!=='string'||!/^(-?[0-9]+)$/.test(value.Int))throw Error('invalid Int');return BigInt(value.Int);
    }
    case 'f64':return __dfCapture(value);
    case 'f32':{
      if(typeof value==='number'&&Number.isFinite(value)){const bits=__bits(value);if((bits&0x7fffffff)===0x7f800000)throw Error('f32 overflow requires F32Bits');return bits;}
      if(!tagged('F32Bits')||!Number.isInteger(value.F32Bits)||value.F32Bits<0||value.F32Bits>4294967295)throw Error('invalid f32');return value.F32Bits;
    }
    case 'bool':if(typeof value!=='boolean')throw Error('invalid Bool');return value;
    case 'unit':if(value!==null)throw Error('invalid Unit');return null;
    case 'string':if(typeof value!=='string'||!value.isWellFormed())throw Error('invalid String');return value;
    case 'id':if(typeof value!=='string'||! /^[0-9a-fA-F]{32}$/.test(value))throw Error('invalid ID');return value.toLowerCase();
    case 'enum':if(!type.variants.includes(value))throw Error('invalid enum');return value;
    case 'list':case 'vector':{
      if(!Array.isArray(value)&&!(ArrayBuffer.isView(value)&&!(value instanceof DataView)))throw Error('invalid list');
      if(type.kind==='vector'&&value.length!==type.size)throw Error('invalid vector length');
      return __mapper(type.element.kind)(value,input,type.element);
    }
    case 'record':if(!value||typeof value!=='object'||Array.isArray(value)||!type.fields.every(f=>Object.hasOwn(value,f.name)))throw Error('invalid record');if((typeof __recordElisions!=='undefined'&&__recordElisions.has(type.name))){const f=type.fields[0];return input(value[f.name],f.type);}return Object.fromEntries(type.fields.map(f=>[f.name,input(value[f.name],f.type)]));
    case 'option':if(tagged('Some'))return {Some:input(value.Some,type.element)};if(tagged('None')&&value.None===null)return {None:null};throw Error('invalid Option');
    case 'result':{const key=typeof __sumSpecs==='undefined'?null:__sumKey(type),flat=key!==null&&__sumSpecs.has(key);if(tagged('Ok')){const child=input(value.Ok,type.ok);return flat?__sumMake(key,true,child):{Ok:child};}if(tagged('Err')){const child=input(value.Err,type.error);return flat?__sumMake(key,false,child):{Err:child};}throw Error('invalid Result');}
    default:throw Error('unsupported public value type');
  }
}
// Mutable host replies must not retain references into compiled state or its outbox.
// State results must own mutable containers. Compile the declared schema once:
// scalars need no structured clone, while nested records/lists remain detached.
function __ownershipSchema(type){
 // Nominal references and expanded declarations name the same checked sort.
 // Distinct source records retain distinct keys even if a layout erases them.
 if(type.kind==='ref'||type.kind==='record'&&type.name)return ['named',type.name];
 switch(type.kind){
  case 'list':case 'vector':return [type.kind,type.size??null,__ownershipSchema(type.element)];
  case 'option':return ['option',__ownershipSchema(type.element)];
  case 'result':return ['result',__ownershipSchema(type.ok),__ownershipSchema(type.error)];
  case 'record':return ['record',type.fields.map(f=>[f.name,__ownershipSchema(f.type)])];
  default:return type;
 }
}
function __ownedResult(copy,nested,type){
 const key='owned-state:'+JSON.stringify(__ownershipSchema(type));
 let schema=__conversionKeys.get(key);
 if(!schema){schema={};__conversionKeys.set(key,schema);}
 const owned=(value,context)=>{
  if(!context&&!nested)return copy(value,null);
  const memo=context||new WeakMap();
  if(value===null||typeof value!=='object')return copy(value,memo);
  let entries=memo.get(schema);if(!entries){entries=new WeakMap();memo.set(schema,entries);}
  if(entries.has(value))return entries.get(value);
  const result=copy(value,memo);entries.set(value,result);return result;
 };
 owned.container=true;return owned;
}
function __stateResult(type){
 switch(type.kind){
  // State storage is always exact bits, independently of pure helper carriers.
  case 'f32':return value=>{const number=__float(value);return Number.isFinite(number)?number:{F32Bits:value};};
  case 'ref':{let resolved;const copy=(value,context)=>(resolved??=__stateResult(__namedTypes[type.name]))(value,context);copy.container=true;return copy;}
  case 'record':{if((typeof __recordElisions!=='undefined'&&__recordElisions.has(type.name))){const f=type.fields[0],copy=__stateResult(f.type);return __ownedResult((value,context)=>({[f.name]:copy(value,context)}),copy.container,type);}const fields=type.fields.map(f=>[f.name,__stateResult(f.type)]);
   // A loop builds the same own data properties as Object.fromEntries without
   // the intermediate entry arrays; only __proto__ needs defineProperty.
   const plain=fields.every(([name])=>name!=='__proto__');
   return __ownedResult(plain?(value,context)=>{const result={};for(let i=0;i<fields.length;i++){const field=fields[i];result[field[0]]=field[1](value[field[0]],context);}return result;}:(value,context)=>Object.fromEntries(fields.map(([name,copy])=>[name,copy(value[name],context)])),fields.some(([,copy])=>copy.container),type);}
  case 'list':case 'vector':{
   const copy=__stateResult(type.element),map=__mapper(type.element.kind);
   // State capture and the kernel both produce private dense arrays. Their
   // words are public scalars already. Preserve the invocation's ownership
   // memo and leave validation of borrowed input arrays on the element path.
   if(map===__mapWords&&copy===__identity)
    return __ownedResult((value,context)=>Array.isArray(value)?value.slice():map(value,copy,context),false,type);
   return __ownedResult((value,context)=>map(value,copy,context),copy.container,type);
  }
  case 'option':{const copy=__stateResult(type.element);return __ownedResult((value,context)=>Object.hasOwn(value,'Some')?{Some:copy(value.Some,context)}:{None:null},copy.container,type);}
  case 'result':{const ok=__stateResult(type.ok),err=__stateResult(type.error),key=typeof __sumSpecs==='undefined'?null:__sumKey(type),flat=key!==null&&__sumSpecs.has(key);return __ownedResult((value,context)=>{const v=flat?__sumView(key,value):value;return Object.hasOwn(v,'Ok')?{Ok:ok(v.Ok,context)}:{Err:err(v.Err,context)};},ok.container||err.container,type);}
  default:return __representation(type,true);
 }
}
function __stateOutput(value,type){return __stateResult(type)(value);}
// @helper __u64
const __u64 = n => BigInt.asUintN(64, n);
// @helper __div
function __div(a, b, fallback, signed, remainder) {
  if (b === 0 || b === 0n || (signed && a === -2147483648 && b === -1)) return fallback();
  return typeof a === 'bigint' ? (remainder ? a % b : a / b) :
    ((remainder ? a % b : Math.trunc(a / b)) + 0); // integer zero has no sign
}
// @helper __at
function __at(xs, index, fallback) { return index < xs.length ? xs[index] : fallback(); }
// @helper __map
// Ordinary arrays retain the declared result element type when input is typed.
function __map(xs, fn) {
  const out = new Array(xs.length);
  for (let i = 0; i < xs.length; i++) out[i] = fn(xs[i], i);
  return out;
}
// @helper __filter
function __filter(xs, fn) {
  const out = [];
  for (let i = 0; i < xs.length; i++) if (fn(xs[i])) out.push(xs[i]);
  return out;
}
// @helper __concat
function __concat(xs, ys) {
  const left = xs.length, right = ys.length, out = new Array(left + right);
  for (let i = 0; i < left; i++) out[i] = xs[i];
  for (let i = 0; i < right; i++) out[left + i] = ys[i];
  return out;
}
// @helper __zip
function __zip(xs, ys, fn) {
  const n = Math.min(xs.length, ys.length), out = new Array(n);
  for (let i = 0; i < n; i++) out[i] = fn(xs[i], ys[i]);
  return out;
}
// @helper __repeat
function __repeat(n, initial, fn) { let value = initial; for (let i = 0; i < n; i++) value = fn(i, value); return value; }
// @helper __foldr
function __foldr(xs, initial, fn) { let value = initial; for (let i = xs.length - 1; i >= 0; i--) value = fn(xs[i], value); return value; }
// @helper __scan
function __scan(xs, zero, add) {
  let value = zero; const out = new Array(xs.length);
  for (let i = 0; i < xs.length; i++) out[i] = value = add(value, xs[i]);
  return out;
}
// @helper __sort
const __sort = xs => Array.from(xs).sort((a,b) => a < b ? -1 : a > b ? 1 : 0);

// @helper __wordSort
function __wordSort(xs,Storage){
 const sorted=Storage.from(xs).sort(),out=new Array(sorted.length);
 for(let i=0;i<sorted.length;i++)out[i]=sorted[i];
 return out;
}

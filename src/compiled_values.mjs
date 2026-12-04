// Handles have no mutable private payload surface. Membership and type identity
// are checked by this module's closure; copied/foreign objects cannot forge them.
// The payload is a private field of the frozen handle, so it lives and dies
// with the handle and no module-wide table grows with every capture and call.
// A handle's prototype is a frozen empty object without a constructor: the
// class is not reachable from a handle, and a handle has no properties.
// Each sealed class is written out where it is used. Classes made by one
// shared factory would share the engine's feedback for the field test while
// each having its own private name, and the test would stop being a fast one.
class __CompiledHandle{
 #entry;
 constructor(entry){this.#entry=entry;Object.freeze(this);}
 static entry(handle){return handle!==null&&typeof handle==='object'&&#entry in handle?handle.#entry:undefined;}
}
Object.setPrototypeOf(__CompiledHandle.prototype,null);delete __CompiledHandle.prototype.constructor;Object.freeze(__CompiledHandle.prototype);
const __compiledBindings=new WeakMap();
function __compiledTypedEntry(handle,codec){return __compiledEntry(handle,codec.identity,__compiledBindings.get(codec).policy);}
function __compiledResult(codec,value){return __compiledHandle(codec.identity,value,true,__compiledBindings.get(codec).policy);}
function __compiledHandle(identity,value,guaranteed=false,policy=null){return new __CompiledHandle({identity,value,guaranteed,policy});}
function __compiledEntry(handle,identity,policy=undefined){
 const entry=__CompiledHandle.entry(handle);
 if(!entry||entry.identity!==identity||policy!==undefined&&entry.policy!==policy)throw Error('compiled value type or owner mismatch');
 return entry;
}
function __compiledUnwrap(handle,identity,policy=undefined){return __compiledEntry(handle,identity,policy).value;}
// Emit the portable schema's framing/scalar events without creating a buffer
// or exposing private composite nodes. Only this wrapper receives callbacks
// from the literal writer; host visitors never receive those closures.
function __compiledValueEvents(sink,limits){
 const methods=['begin','end','byte','word','wide','text','count'];
 for(const name of methods)if(typeof sink?.[name]!=='function')throw Error('compiled value visitor method: '+name);
 const budget=createValueCaptureBudget(limits);let depth=0,closed=false;
 const active=()=>{if(closed)throw Error('compiled value visitor is closed');};
 const writer=Object.freeze({
  openFrame(){active();budget.enter(depth,4);depth++;sink.begin();return 0;}
  ,closeFrame(){active();if(depth===0)throw Error('wire frame boundary');try{sink.end();}finally{depth--;}}
  ,frame(emit){active();budget.enter(depth,4);depth++;sink.begin();try{emit();sink.end();}finally{depth--;}}
  ,byte(value){active();budget.add(1);sink.byte(value);}
  ,word(value){active();budget.add(4);sink.word(value);}
  ,wide(value){active();budget.add(8);sink.wide(value);}
  ,text(value){active();budget.text(value);sink.text(value);}
  ,count(value){active();budget.add(4);if(value>budget.remaining)throw Error('wire sequence size');sink.count(value);}
 });
 return {writer,close(){closed=true;}};
}
function __compiledReduction(factory,root,reduce,identity,policy){
 if(typeof factory!=='function')throw Error('compiled reduction factory');
 const reducers=[],seen=new Set(),nodes=__reductionNodes();
 const prepare=index=>{
  if(seen.has(index))return;seen.add(index);
  const node=nodes[index];
  for(const child of node.children)prepare(child);
  const reducer=factory(node,index);
  if(node.kind==='list'||node.kind==='vector'){
   const start=reducer?.start,step=reducer?.step,finish=reducer?.finish;
   if(typeof start!=='function'||typeof step!=='function'||typeof finish!=='function')throw Error('compiled collection reduction');
   reducers[index]=Object.freeze({start,step,finish});
  }else{
   if(typeof reducer!=='function')throw Error('compiled value reduction');
   reducers[index]=reducer;
  }
 };
 prepare(root);Object.freeze(reducers);
 return Object.freeze(function(handle,context,limits=undefined){
  const value=__compiledUnwrap(handle,identity,policy),budget=createValueCaptureBudget(limits);
  return reduce(value,reducers,budget,0,context);
 });
}
function __compiledCodec(schema,capture,read,write,copy,constructorRoot,reductionRoot,reduce,portableFused=false,compactFused=false,policy){
 const privateCodec=createCompiledValueCodec(schema,read),publicCodec=privateCodec;
 let fusedCodec;const fused=()=>fusedCodec??=createFusedValueCodec(schema,read);
 const identity=schema.identity;
 let captureKeys;
 const codec=Object.freeze({
  identity,
  descriptor:publicCodec.descriptor,
  resolve(type){return publicCodec.resolve(type);},
  // An omitted limit reaches the budget as the shared default; a fresh empty
  // object would be merged and validated on every capture.
  capture(value,limits=undefined){
   return __compiledHandle(identity,capture(value,createValueCaptureBudget(limits),0),false,policy);
  },
  decode(bytes,limits={}){return __compiledHandle(identity,(portableFused?fused():privateCodec).decode(bytes,limits),false,policy);},
  decodeCompact(bytes,limits={}){return __compiledHandle(identity,(compactFused?fused():privateCodec).compact().decode(bytes,limits),false,policy);},
  decodeFused(bytes,limits={}){return __compiledHandle(identity,fused().decode(bytes,limits),false,policy);},
  decodeCompactFused(bytes,limits={}){return __compiledHandle(identity,fused().compact().decode(bytes,limits),false,policy);},
  encode(handle,limits={}){const value=__compiledUnwrap(handle,identity,policy);return publicCodec.encodeWith(writer=>write(writer,value,false),limits);},
  encodeCompact(handle,limits={}){const value=__compiledUnwrap(handle,identity,policy);return publicCodec.compact().encodeWith(writer=>write(writer,value,true),limits);},
  materialize(handle,limits=undefined){return copy(__compiledUnwrap(handle,identity,policy),createValueCaptureBudget(limits),0);},
  isGuaranteed(handle){return __compiledEntry(handle,identity,policy).guaranteed===true;},
  // A dataless identity for an already private immutable capture. This does
  // not establish validity and never exposes its backing value. Aliased result
  // handles may reuse conversion work without interning primitive values.
  captureKey(handle,create=true){
   const value=__compiledEntry(handle,identity,policy).value;
   if(value===null||typeof value!=='object')return handle;
   let key=captureKeys?.get(value);
   if(key===undefined&&create){key=Object.freeze(Object.create(null));(captureKeys??=new WeakMap()).set(value,key);}
   return key;
  },
  builder(limits=undefined){return __valueBuilder(__constructorNodes(),constructorRoot,identity,limits,policy);},
  reducer(factory){return __compiledReduction(factory,reductionRoot,reduce,identity,policy);},
  visit(handle,sink,limits={}){
   const value=__compiledUnwrap(handle,identity,policy),events=__compiledValueEvents(sink,limits);
   try{write(events.writer,value,false);}finally{events.close();}
  },
 });
 __compiledBindings.set(codec,{publicCodec,write,capture,policy});return codec;
}

function __compiledEncodeResult(entry,value,limits,compact){
 const {publicCodec,write}=__compiledBindings.get(entry.result());
 return (compact?publicCodec.compact():publicCodec).encodeWith(writer=>write(writer,value,compact),limits);
}

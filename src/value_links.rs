//! Literal adapters over independently emitted immutable-value libraries.
//! The core checks policy correspondence; private codec membership establishes
//! a value's guarantee. Ordinary capture/materialization preserves carriers.
use super::{Emission, lower, quote};
use ink_core::{core::CheckedModule, value_interfaces::CheckedLink, LangResult};
use serde_json::json;
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet}, sync::Arc};

pub struct LinkInput {
    pub name: String,
    pub witness: CheckedLink,
    pub source: Arc<LibraryEmission>,
}

/// The source and emitted body cannot be replaced independently by a caller.
/// Runtime writes this body and these exact dependencies into the bundle.
pub struct LibraryEmission {
    checked: CheckedModule,
    emission: Emission,
    filename: String,
    dependencies: Vec<Arc<LibraryEmission>>,
}
impl LibraryEmission {
    pub fn checked(&self) -> &CheckedModule { &self.checked }
    pub fn emission(&self) -> &Emission { &self.emission }
    pub fn filename(&self) -> &str { &self.filename }
    pub fn dependencies(&self) -> &[Arc<LibraryEmission>] { &self.dependencies }
}

pub fn lower_library(module:&CheckedModule, links:Vec<LinkInput>) -> LangResult<Arc<LibraryEmission>> {
    if links.len()>64 {return Err("immutable library link budget".into());}
    let mut emission=lower(module)?;
    let mut imports=String::new();let mut adapters=String::new();
    let mut entries=vec![];let mut receipt=vec![];let mut names=BTreeSet::new();
    let mut dependencies=vec![];let mut providers=BTreeMap::new();
    for (index,link) in links.into_iter().enumerate() {
        if link.name.is_empty()||link.name.len()>128||!names.insert(link.name.clone()) {
            return Err("immutable library link name".into());
        }
        link.witness.require_target(module)?;
        if link.witness.source().bytes()?!=link.source.checked.bytes()? {
            return Err("immutable library provider source mismatch".into());
        }
        super::compiled_values::require_capability(module.program(),link.witness.target_function())?;
        super::compiled_values::require_capability(link.source.checked.program(),&link.witness.source_endpoint().function)?;
        for candidate in &dependencies {
            let candidate:&Arc<LibraryEmission>=candidate;
            if candidate.filename()==link.source.filename() && (candidate.checked.bytes()?!=link.source.checked.bytes()?
                ||candidate.emission.javascript!=link.source.emission.javascript) {
                return Err("immutable library artifact name collision".into());
            }
        }
        for (body,name) in [(&emission,link.witness.target_function()),(link.source.emission(),link.witness.source_endpoint().function.as_str())] {
            let entry=body.manifest["wire"]["functions"].as_object().and_then(|entries|entries.get(name))
                .ok_or("immutable library endpoint has no compiled value ABI")?;
            if !entry["unsupported"].is_null() {return Err("immutable library endpoint has no compiled value ABI".into());}
        }
        let provider=if let Some(provider)=providers.get(link.source.filename()) {*provider} else {
            let provider=providers.len();
            imports.push_str(&format!("import {{compiledValues as __linkedSource{provider}}} from {};\n",quote(&format!("./{}",link.source.filename()))));
            providers.insert(link.source.filename.clone(),provider);
            dependencies.push(link.source.clone());provider
        };
        let endpoint=link.witness.source_endpoint();
        let source_codec=if let Some(parameter)=endpoint.parameter {
            format!("__linkedSource{provider}[{}].params[{parameter}]",quote(&endpoint.function))
        } else {format!("__linkedSource{provider}[{}].result",quote(&endpoint.function))};
        let target=quote(link.witness.target_function());let at=link.witness.target_parameter();
        let function=module.program().functions.iter().find(|f|f.name==link.witness.target_function()).ok_or("immutable target entry")?;
        let arity=function.params.len();
        // A fixed, private default capture policy belongs to this link's
        // lifetime. Per-call host option objects never key the cache.
        adapters.push_str(&format!(r#"
let __linkedCache{index}=new WeakMap(),__linkedCount{index}=0,__linkedBytes{index}=0,__linkedHits{index}=0,__linkedMisses{index}=0;
function __linkedImport{index}(handle){{
 const source={source_codec},established=source.isGuaranteed(handle);
 let key=source.captureKey(handle,false),target=key===undefined?undefined:__linkedCache{index}.get(key);
 if(target===undefined){{
  __linkedMisses{index}=Math.min(1000000000,__linkedMisses{index}+1);
  const codec=compiledValues[{target}].params[{at}],binding=__compiledBindings.get(codec),budget=createValueCaptureBudget();
  const value=binding.capture(source.materialize(handle),budget,0);
  target=__compiledHandle(codec.identity,value,false,binding.policy);
  if(__linkedCount{index}<256&&budget.bytes<=4194304-__linkedBytes{index}){{
   key??=source.captureKey(handle);__linkedCache{index}.set(key,target);__linkedCount{index}++;__linkedBytes{index}+=budget.bytes;
  }}
 }}else __linkedHits{index}=Math.min(1000000000,__linkedHits{index}+1);
 if(established)__compiledTypedEntry(target,compiledValues[{target}].params[{at}]).guaranteed=true;
 return target;
}}
function __linkedCall{index}(handle,args=[]){{
 if(!Array.isArray(args)||args.length!=={arity}-1)throw Error('immutable linked argument count');
 const entry=__compiledEntries.get({target}),values=new Array({arity});let next=0;
 for(let i=0;i<{arity};i++){{
  const value=i==={at}?__linkedImport{index}(handle):args[next++];
  __compiledTypedEntry(value,entry.params[i]());values[i]=value;
 }}
 return callCompiled({target},values);
}}
"#));
        entries.push(format!("[{},Object.freeze({{import:__linkedImport{index},call:__linkedCall{index},clear(){{__linkedCache{index}=new WeakMap();__linkedCount{index}=0;__linkedBytes{index}=0;__linkedHits{index}=0;__linkedMisses{index}=0;}},stats(){{return {{admissions:__linkedCount{index},charged_bytes:__linkedBytes{index},hits:__linkedHits{index},misses:__linkedMisses{index},max_admissions:256,max_charged_bytes:4194304}};}}}})]",quote(&link.name)));
        receipt.push(json!({"name":link.name,"provider":link.source.filename(),"source_endpoint":endpoint,
            "target_function":link.witness.target_function(),"target_parameter":at,
            "scope":"Exact source predicate/type closure; private captured policy and value membership; ordinary target capture and dynamic requires"}));
    }
    emission.javascript=imports+&emission.javascript+&adapters+&format!("\nexport const linkedValues=Object.freeze(Object.fromEntries([{}]));\n",entries.join(","));
    emission.manifest["immutable_links"]=json!(receipt);
    emission.manifest["javascript_sha256"]=json!(format!("{:x}",Sha256::digest(emission.javascript.as_bytes())));
    let filename=format!("ink-library-{}.mjs",emission.manifest["javascript_sha256"].as_str().ok_or("immutable library artifact identity")?);
    Ok(Arc::new(LibraryEmission {checked:module.clone(),emission,filename,dependencies}))
}

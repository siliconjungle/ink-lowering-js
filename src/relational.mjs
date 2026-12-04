// Captured policies and projected nodes are module-private immutable values.
function __relationRestore(c,index,key,old){
 const p=c.projections[index],group=p.keys.get(key);
 if(group!==undefined){const bucket=p.groups.get(group);bucket.delete(key);if(bucket.size===0)p.groups.delete(group);p.keys.delete(key);}
 if(old){const [group,row]=old;let bucket=p.groups.get(group);if(!bucket)p.groups.set(group,bucket=new Map());bucket.set(key,row);p.keys.set(key,group);}
}
function __relationRemember(rt,undo){if(rt.host||rt.relationAction)rt.undo.push([-1,undo]);}
function __relationRead(rt,index){
 if(rt.relationCache===undefined){
  const c={projections:__relationPolicy.projections.map(()=>({groups:new Map(),keys:new Map()})),totals:__relationPolicy.joins.map(()=>0n)};
  for(let i=0;i<c.projections.length;i++){
   const policy=__relationPolicy.projections[i];
   for(const [key,source]of rt.tables[policy.root]){const row=policy.project(key,source);if(policy.active(key,row))__relationRestore(c,i,key,[policy.group(key,row),row]);}
  }
  for(let j=0;j<__relationPolicy.joins.length;j++){
   const policy=__relationPolicy.joins[j],left=c.projections[policy.left],right=c.projections[policy.right];let total=0n;
   for(const [group,lefts]of left.groups){const rights=right.groups.get(group);if(rights)for(const [lk,l]of lefts)for(const [rk,r]of rights)total=BigInt.asUintN(64,total+policy.pair(lk,l,rk,r));}
   c.totals[j]=total;
  }
  __relationRemember(rt,()=>{rt.relationCache=undefined;});rt.relationCache=c;
 }
 return rt.relationCache.totals[index];
}
function __relationWrite(rt,root,key,source){
 const c=rt.relationCache;if(c===undefined)return;
 for(let i=0;i<__relationPolicy.projections.length;i++){
  const policy=__relationPolicy.projections[i];if(policy.root!==root)continue;
  const p=c.projections[i],group=p.keys.get(key),old=group===undefined?null:[group,p.groups.get(group).get(key)];
  let next=null;if(source!==undefined){const row=policy.project(key,source);if(policy.active(key,row))next=[policy.group(key,row),row];}
  const before=c.totals.slice();
  // Save exact before-images before changing any cache state; failures retry.
  __relationRemember(rt,()=>{__relationRestore(c,i,key,old);c.totals=before;});
  for(let j=0;j<__relationPolicy.joins.length;j++){
   const join=__relationPolicy.joins[j],onLeft=join.left===i;if(!onLeft&&join.right!==i)continue;
   const other=c.projections[onLeft?join.right:join.left];let total=c.totals[j];
   for(const [remove,item]of [[true,old],[false,next]])if(item){const [group,row]=item,bucket=other.groups.get(group);if(bucket)for(const [otherKey,otherRow]of bucket){const word=onLeft?join.pair(key,row,otherKey,otherRow):join.pair(otherKey,otherRow,key,row);total=BigInt.asUintN(64,remove?total-word:total+word);}}
   c.totals[j]=total;
  }
  __relationRestore(c,i,key,next);
 }
}

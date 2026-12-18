import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import * as m from './program.mjs';
import * as foreign from './program.mjs?second-instance';

const cases = JSON.parse(readFileSync(new URL('cases.json', import.meta.url)));
const invoke = m.callPreparedCompiledInto;
let total = 0;
for (const {name, args, expected} of cases) {
  const codec = m.compiledValues[name];
  const records = name.startsWith('r');
  const handles = args.map((v,i) => codec.params[i].capture(v));
  for (let mask=0; mask < 1 << args.length; mask++) {
    const bound = handles.flatMap((handle,i) => mask & (1<<i) ? [[i,handle]] : []);
    const token = m.prepareCompiled(name, bound.reverse());
    const dynamic = handles.filter((_,i) => !(mask & (1<<i)));
    const out = Array(expected.length + 1).fill('tail');
    const reads = [], views = [];
    for (const [i,handle] of dynamic.entries()) {
      Object.defineProperty(views, i, {get(){
        reads.push(i);
        if (i === dynamic.length-1) {
          // A getter can reenter the same token with different arguments.
          const other = dynamic.map(() => codec.params[0].capture(13)), nested = [];
          const items = args.map((v,j) => mask & (1<<j) ? v : 13);
          assert.equal(invoke(token,other,nested), expected.length);
          assert.deepEqual(nested,records ? [{items}] : items);
          if (records) nested[0].items.length = 0;
        }
        return handle;
      }});
    }
    assert.equal(invoke(token, views, out), expected.length);
    assert.deepEqual(reads, dynamic.map((_,i)=>i));
    assert.deepEqual(out, [...expected,'tail']);
    assert.deepEqual(codec.result.materialize(m.callPreparedCompiled(token,dynamic)), expected);
    if (records) {
      out[0].items.push(0);
      assert.equal(invoke(token,dynamic,out), expected.length);
      assert.deepEqual(out, [...expected,'tail']);
    }
    if (dynamic.length) {
      const untouched = new Proxy([], {set(){throw Error('premature destination write');}});
      for (const bad of [{}, foreign.compiledValues.p1.params[0].capture(1), m.compiledValues.p1.result.capture([1])]) {
        const changed = dynamic.slice();
        changed[changed.length-1] = bad;
        assert.throws(()=>invoke(token,changed,untouched), /type or owner mismatch/);
      }
      const error = Error('argument read');
      const changing = dynamic.slice();
      Object.defineProperty(changing, dynamic.length-1, {get(){throw error;}});
      assert.throws(()=>invoke(token, changing, untouched), e=>e===error);
      assert.deepEqual(out, [...expected,'tail']);
      assert.equal(invoke(token, dynamic, out), expected.length);
    }
    total++;
  }
}
assert.equal(total,126);
for (const name of ['checked','checked_rows']) {
  const codec = m.compiledValues[name];
  const x = codec.params[0].capture(4), y = codec.params[1].capture(2), ok = codec.params[1].capture(9);
  for (let mask=0; mask<4; mask++) {
    const bound = [x,y].flatMap((v,i) => mask & (1<<i) ? [[i,v]] : []);
    const args = [x,y].filter((_,i) => !(mask & (1<<i)));
    const token = m.prepareCompiled(name,bound), out = [88,88];
    assert.throws(()=>invoke(token,args,out), /precondition/);
    assert.deepEqual(out,[88,88]);
    if (!(mask & 2)) {
      args[args.length-1] = ok;
      if (name==='checked_rows') {
        assert.equal(invoke(token,args,out),1);
        assert.deepEqual(out,[{items:[4,9]},88]);
      } else {
        assert.equal(invoke(token,args,out),2);
        assert.deepEqual(out,[4,9]);
      }
    }
  }
}

// Detach every record, even when the implementation returns its input.
// Writes may reenter or fail. A failure preserves earlier writes only.
const rows = [{items:[1,2]}, {items:[3]}], codec = m.compiledValues.echo;
const input = codec.params[0].capture(rows), other = codec.params[0].capture([{items:[9]}]);
const token = m.prepareCompiled('echo',[]), writes = [], stop = Error('setter');
const sink = {
  set 0(record) {
    const nested = [];
    assert.equal(invoke(token,[other],nested),1);
    assert.deepEqual(nested,[{items:[9]}]);
    record.items.push(7);
    writes.push(record);
  },
  set 1(_) { throw stop; }
};
assert.throws(()=>invoke(token,[input],sink), e=>e===stop);
assert.deepEqual(writes,[{items:[1,2,7]}]);
const retry = [];
assert.equal(invoke(token,[input],retry),2);
assert.deepEqual(retry,rows);
assert.deepEqual(codec.params[0].materialize(input),rows);

// The identity body has no collection operations of its own. Count only
// argument preparation for this call, outside setup and verification.
const {slice,map} = Array.prototype;
let slices = 0, maps = 0;
try {
  Array.prototype.slice = function(...args) { slices++; return Reflect.apply(slice,this,args); };
  Array.prototype.map = function(...args) { maps++; return Reflect.apply(map,this,args); };
  invoke(token,[input],retry);
} finally {
  Array.prototype.slice = slice;
  Array.prototype.map = map;
}
assert.deepEqual([slices,maps],[0,0]);
assert.deepEqual(retry,rows);

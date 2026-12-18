import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import * as m from './program.mjs';
import * as foreign from './program.mjs?second-instance';

const cases = JSON.parse(readFileSync(new URL('cases.json', import.meta.url)));
const invoke = m.callPreparedCompiledInto;
let total = 0;
for (const {name, args, expected} of cases) {
  const codec = m.compiledValues[name];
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
          assert.equal(invoke(token,other,nested), expected.length);
          assert.deepEqual(nested,args.map((v,j) => mask & (1<<j) ? v : 13));
        }
        return handle;
      }});
    }
    assert.equal(invoke(token, views, out), expected.length);
    assert.deepEqual(reads, dynamic.map((_,i)=>i));
    assert.deepEqual(out, [...expected,'tail']);
    assert.deepEqual(codec.result.materialize(m.callPreparedCompiled(token,dynamic)), expected);
    if (dynamic.length) {
      for (const bad of [{}, foreign.compiledValues.p1.params[0].capture(1), m.compiledValues.p1.result.capture([1])]) {
        const changed = dynamic.slice();
        changed[changed.length-1] = bad;
        assert.throws(()=>invoke(token,changed,out), /type or owner mismatch/);
      }
      const error = Error('argument read');
      const changing = dynamic.slice();
      Object.defineProperty(changing, dynamic.length-1, {get(){throw error;}});
      assert.throws(()=>invoke(token, changing, out), e=>e===error);
      assert.deepEqual(out, [...expected,'tail']);
      assert.equal(invoke(token, dynamic, out), expected.length);
    }
    total++;
  }
}
assert.equal(total,63);
const codec = m.compiledValues.checked;
const x = codec.params[0].capture(4), y = codec.params[1].capture(2), ok = codec.params[1].capture(9);
for (let mask=0; mask<4; mask++) {
  const bound = [x,y].flatMap((v,i) => mask & (1<<i) ? [[i,v]] : []);
  const args = [x,y].filter((_,i) => !(mask & (1<<i)));
  const token = m.prepareCompiled('checked',bound), out = [88,88];
  assert.throws(()=>invoke(token,args,out), /precondition/);
  assert.deepEqual(out,[88,88]);
  if (!(mask & 2)) {
    args[args.length-1] = ok;
    assert.equal(invoke(token,args,out),2);
    assert.deepEqual(out,[4,9]);
  }
}

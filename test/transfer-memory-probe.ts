// SPDX-License-Identifier: Apache-2.0

import { heapCollection } from "./worker-iterator-memory-probe";

// Collect in a host callback: the resumed consumer frame can otherwise root its last packet.
export const transferPacketMemoryProbe = (module: string): string => `
import { strict as assert } from 'node:assert';
import { encodeUpdates } from ${JSON.stringify(module)};
${heapCollection}
async function owner(retain,array) {
  const value={text:'source'.repeat(450000)};
  const source=array?[{ok:true,value}]:(function*(){yield {ok:true,value};})();
  const stream=encodeUpdates(source);
  await stream.next();
  const packet=await stream.next();
  assert(packet.done===false&&packet.value.ok,'Missing transfer packet');
  return {stream,reference:new WeakRef(packet.value.value),held:retain?packet.value.value:undefined};
}
async function sample(retain,array) {
  const state=await owner(retain,array);
  try {
    await collectHeap();
    assert(state.reference.deref()!==undefined,'Active packet control missed');
    if(array)await state.stream[Symbol.asyncDispose]();
    else assert((await state.stream.close()).ok,'Transfer cleanup failed');
    await collectHeap();
    assert.equal(state.reference.deref()!==undefined,retain,'Closed transfer retained its last packet');
    if(retain)assert(state.held.byteLength>0,'Held packet lost storage');
  } finally {
    await state.stream.close();
    state.stream=undefined;
    state.held=undefined;
  }
}
for(const array of [false,true]) {
  await sample(true,array);
  await collectHeap();
  await sample(false,array);
  await collectHeap();
}
console.log('transfer packet ownership: held controls and closed handles passed');
`;

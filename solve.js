// solve.js: a faster drop-in for makefun-diff 1.0.0's diffPatch: run(input) returns the same answer for every input.
// The work runs in fastdiff.wasm (built from wasm/src/lib.rs), on JSON bytes: run() hands it one case as JSON and
// reads its answer back. The harness's path (main.ts -> diff.cjs) hands it the whole cases.json file instead. MIT.
const fs = require('fs');

const w = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(__dirname + '/fastdiff.wasm')), {}).exports;

/** makefun-diff 1.0.0's answer for one case's input { old, new }. */
function run(input) {
  const bytes = Buffer.from(JSON.stringify([{ id: 'x', input: { old: input.old, new: input.new } }]));
  const at = w.input_ptr(bytes.length); // may grow the memory: read memory.buffer after it
  new Uint8Array(w.memory.buffer, at, bytes.length).set(bytes);
  const n = w.solve(bytes.length);
  return JSON.parse(Buffer.from(w.memory.buffer, w.output_ptr(), n).toString('utf8'))[0];
}

module.exports = { run };

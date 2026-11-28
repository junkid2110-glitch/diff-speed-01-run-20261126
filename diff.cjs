'use strict';
// The program the harness runs (main.ts requires this file): reads /input/cases.json into fastdiff.wasm's memory,
// answers every case there (makefun-diff 1.0.0's answers), and writes /output/answers.json from its memory.
// MAKEFUN_INPUT_DIR and MAKEFUN_OUTPUT_DIR stand in for /input and /output outside a container. MIT licence.
const fs = require('fs');
// --no-incremental-marking as the house baseline runs; --liftoff-only compiles fastdiff.wasm with V8's baseline
// compiler alone: its fast compile costs less CPU than optimized code would save on one run, and nothing tiers up.
require('v8').setFlagsFromString('--no-incremental-marking --liftoff-only');
const w = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(__dirname + '/fastdiff.wasm')), {}).exports;
const fd = fs.openSync((process.env.MAKEFUN_INPUT_DIR || '/input') + '/cases.json', 'r');
const len = fs.fstatSync(fd).size;
const at = w.input_ptr(len); // may grow the memory: read memory.buffer after it
const view = new Uint8Array(w.memory.buffer, at, len);
for (let got = 0; got < len; ) got += fs.readSync(fd, view, got, len - got, got);
fs.closeSync(fd);
const n = w.solve(len);
fs.writeFileSync((process.env.MAKEFUN_OUTPUT_DIR || '/output') + '/answers.json', new Uint8Array(w.memory.buffer, w.output_ptr(), n));

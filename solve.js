// solve.js: a faster drop-in for makefun-diff 1.0.0's diffPatch (same answer for every input).
// Lines become integer ids, then the same greedy Myers search runs on typed arrays, pruned by a lower bound
// that provably keeps every state the reference's chosen path depends on. MIT licence.

const DEAD = -1;

/** Split a text into its lines (each keeps its "\n"; a last line without one is a line too). */
function linesOf(text) {
  const out = [];
  let start = 0;
  const len = text.length;
  for (;;) {
    const nl = text.indexOf('\n', start);
    if (nl < 0) break;
    out.push(text.slice(start, nl + 1));
    start = nl + 1;
  }
  if (start < len) out.push(text.slice(start));
  return out;
}

/**
 * The reference's greedy Myers search on A[0..n) and B[0..m) (integer ids), returning the kept stretches as a flat
 * list [x0, y0, len0, x1, y1, len1, ...] in order. Same values, same tie-break (deletion when both reach one point),
 * no move past either end, no edge pruning. States whose d + h exceeds U are dropped (h a consistent lower bound on
 * the edits left); with U at least the true distance this cannot change the chosen path. Returns null when U was
 * too small.
 */
function search(A, B, n, m, uA, uB, U) {
  const off = n + m + 1;
  const V = new Int32Array(2 * off + 2).fill(DEAD);
  // trace: per level d, the values of diagonals lo..hi
  let traceCap = 1 << 20;
  let trace = new Int32Array(traceCap);
  const levelLo = [];
  const levelStart = [];
  let tlen = 0;

  const h = (x, y) => {
    const ua = uA[x];
    const ub = uB[y];
    const r = n - x - ua - (m - y - ub);
    return ua + ub + (r < 0 ? -r : r);
  };

  // d = 0
  let x = 0;
  while (x < n && x < m && A[x] === B[x]) x++;
  V[off] = x;
  levelLo.push(0);
  levelStart.push(0);
  trace[tlen++] = x;
  let found = -1;
  let foundK = 0;
  if (x >= n && x >= m) found = 0;
  let lo = 0;
  let hi = 0;
  for (let d = 1; found < 0; d++) {
    if (d > U) return null;
    const nlo = lo - 1;
    const nhi = hi + 1;
    if (tlen + (nhi - nlo + 1) > traceCap) {
      traceCap *= 2;
      const t = new Int32Array(traceCap);
      t.set(trace.subarray(0, tlen));
      trace = t;
    }
    levelLo.push(nlo);
    levelStart.push(tlen);
    let newLo = 1 << 30;
    let newHi = -(1 << 30);
    // V[off+k-1] and V[off+k+1] hold level d-1 (dead outside lo..hi); write level d in place.
    V[off + nlo - 1] = DEAD;
    V[off + nhi + 1] = DEAD;
    for (let k = nlo; k <= nhi; k += 2) {
      const r = V[off + k - 1];
      const a = V[off + k + 1];
      const byDel = r !== DEAD && r < n ? r + 1 : -2;
      const byIns = a !== DEAD && a - k - 1 < m ? a : -2;
      let v;
      if (byDel === -2 && byIns === -2) v = DEAD;
      else {
        x = byDel >= byIns ? byDel : byIns;
        let y = x - k;
        while (x < n && y < m && A[x] === B[y]) {
          x++;
          y++;
        }
        if (d + h(x, y) > U) v = DEAD;
        else {
          v = x;
          if (k < newLo) newLo = k;
          if (k > newHi) newHi = k;
          if (x >= n && y >= m) {
            found = d;
            foundK = k;
            trace[tlen++] = v;
            break;
          }
        }
      }
      trace[tlen++] = v;
    }
    if (found >= 0) break;
    // level d's values are in trace; copy back the live window to V (in-place writes would clobber reads)
    if (newLo > newHi) return null;
    const base = levelStart[d];
    for (let k = nlo; k <= nhi; k += 2) V[off + k] = trace[base + ((k - nlo) >> 1)];
    // the parity-(d-1) slots must read dead at level d+1 only where outside; they are overwritten next round
    for (let k = nlo + 1; k <= nhi - 1; k += 2) V[off + k] = DEAD;
    lo = newLo;
    hi = newHi;
  }

  // Traceback from (found, foundK).
  const at = (d, k) => {
    const l = levelLo[d];
    if (k < l || ((k - l) & 1)) return DEAD;
    const i = (k - l) >> 1;
    const s = levelStart[d];
    const e = d + 1 < levelStart.length ? levelStart[d + 1] : tlen;
    return s + i < e ? trace[s + i] : DEAD;
  };
  const snakes = [];
  let k = foundK;
  let xe = n;
  for (let d = found; d > 0; d--) {
    const r = at(d - 1, k - 1);
    const a = at(d - 1, k + 1);
    const byDel = r !== DEAD && r < n ? r + 1 : -2;
    const byIns = a !== DEAD && a - k - 1 < m ? a : -2;
    const xs = byDel >= byIns ? byDel : byIns;
    if (xe > xs) snakes.push(xs, xs - k, xe - xs);
    if (byDel >= byIns) {
      k = k - 1;
      xe = r;
    } else {
      k = k + 1;
      xe = a;
    }
  }
  if (xe > 0) snakes.push(0, 0, xe);
  // reverse triples
  const out = [];
  for (let i = snakes.length - 3; i >= 0; i -= 3) out.push(snakes[i], snakes[i + 1], snakes[i + 2]);
  return out;
}

function written(op, line) {
  return line.charCodeAt(line.length - 1) === 10 ? op + line : op + line + '\n%\n';
}

export function run(input) {
  const a = linesOf(input.old);
  const b = linesOf(input.new);
  const n = a.length;
  const m = b.length;
  let prefix = 0;
  while (prefix < n && prefix < m && a[prefix] === b[prefix]) prefix++;
  let suffix = 0;
  while (suffix < n - prefix && suffix < m - prefix && a[n - 1 - suffix] === b[m - 1 - suffix]) suffix++;
  const N = n - prefix - suffix;
  const M = m - prefix - suffix;

  // ids for the middle lines, and how often each id occurs on each side
  const ids = new Map();
  const A = new Int32Array(N);
  const B = new Int32Array(M);
  let cntA = [];
  let cntB = [];
  for (let i = 0; i < N; i++) {
    const s = a[prefix + i];
    let v = ids.get(s);
    if (v === undefined) {
      v = ids.size;
      ids.set(s, v);
      cntA.push(0);
      cntB.push(0);
    }
    A[i] = v;
    cntA[v]++;
  }
  for (let i = 0; i < M; i++) {
    const s = b[prefix + i];
    let v = ids.get(s);
    if (v === undefined) {
      v = ids.size;
      ids.set(s, v);
      cntA.push(0);
      cntB.push(0);
    }
    B[i] = v;
    cntB[v]++;
  }
  // unmatchable suffix counts: uA[x] = lines of A[x..N) whose id never occurs in B
  const uA = new Int32Array(N + 1);
  for (let i = N - 1; i >= 0; i--) uA[i] = uA[i + 1] + (cntB[A[i]] === 0 ? 1 : 0);
  const uB = new Int32Array(M + 1);
  for (let i = M - 1; i >= 0; i--) uB[i] = uB[i + 1] + (cntA[B[i]] === 0 ? 1 : 0);

  let snakes = null;
  const h0 = uA[0] + uB[0] + Math.abs(N - uA[0] - (M - uB[0]));
  let U = h0 + Math.max(16, h0 >> 1);
  for (;;) {
    snakes = search(A, B, N, M, uA, uB, U);
    if (snakes !== null) break;
    U = U * 2;
  }

  // kept stretches in whole-text coordinates
  const keeps = [];
  if (prefix > 0) keeps.push(0, 0, prefix);
  for (let i = 0; i < snakes.length; i += 3) keeps.push(snakes[i] + prefix, snakes[i + 1] + prefix, snakes[i + 2]);
  if (suffix > 0) keeps.push(n - suffix, m - suffix, suffix);

  // change runs: between consecutive kept stretches
  const ch = []; // o, p, dels, ins
  let o = 0;
  let p = 0;
  let deleted = 0;
  let inserted = 0;
  const flush = (ko, kp) => {
    if (ko > o || kp > p) {
      ch.push(o, p, ko - o, kp - p);
      deleted += ko - o;
      inserted += kp - p;
    }
  };
  for (let i = 0; i < keeps.length; i += 3) {
    flush(keeps[i], keeps[i + 1]);
    o = keeps[i] + keeps[i + 2];
    p = keeps[i + 1] + keeps[i + 2];
  }
  flush(n, m);

  // hunks
  const nc = ch.length >> 2;
  let hunks = 0;
  const hs = []; // start/end indices of change runs per hunk
  for (let c = 0; c < nc; c++) {
    if (c > 0 && ch[4 * c] - (ch[4 * (c - 1)] + ch[4 * (c - 1) + 2]) <= 6) hs[hs.length - 1] = c;
    else {
      hs.push(c, c);
      hunks++;
    }
  }
  let out = `makefun-diff/1 old=${n} new=${m} hunks=${hunks} deleted=${deleted} inserted=${inserted}\n`;
  for (let hI = 0; hI < hs.length; hI += 2) {
    const f = hs[hI];
    const l = hs[hI + 1];
    const fo = ch[4 * f];
    const fp = ch[4 * f + 1];
    const lo = ch[4 * l];
    const lp = ch[4 * l + 1];
    const ld = ch[4 * l + 2];
    const li = ch[4 * l + 3];
    const oldStart = Math.max(0, fo - 3);
    const newStart = fp - (fo - oldStart);
    const after = Math.min(3, n - (lo + ld));
    const oldEnd = lo + ld + after;
    const newEnd = lp + li + after;
    out += `@ ${oldStart + 1} ${oldEnd - oldStart} ${newStart + 1} ${newEnd - newStart}\n`;
    let at = oldStart;
    for (let c = f; c <= l; c++) {
      const co = ch[4 * c];
      const cp = ch[4 * c + 1];
      const cd = ch[4 * c + 2];
      const ci = ch[4 * c + 3];
      for (; at < co; at++) out += written('=', a[at]);
      for (let i = 0; i < cd; i++) out += written('-', a[co + i]);
      for (let i = 0; i < ci; i++) out += written('+', b[cp + i]);
      at = co + cd;
    }
    for (; at < oldEnd; at++) out += written('=', a[at]);
  }
  return out;
}

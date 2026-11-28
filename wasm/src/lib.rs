//! fastdiff: makefun-diff 1.0.0's patch, computed on the raw bytes of cases.json.
//!
//! The input is JSON written by JSON.stringify, so a line's escaped bytes are equal exactly when the lines are
//! equal: lines are cut at the two-byte escape `\n`, hashed to ids as they are, and copied back out unchanged into
//! the answers' JSON. The edit script is the reference's greedy Myers path (deletion wins ties, no move past
//! either end, no edge pruning), found with the same proven-exact pruning as solve.js's JavaScript version:
//! lines on one side only are set aside, and a state is dropped only when d + (a lower bound on the edits left)
//! exceeds U, an upper bound on the distance (the cost of a real anchored script).
//!
//! MIT licence (see LICENSE at the repository root).

use std::vec::Vec;

const DEAD: i32 = -1;

#[cfg(feature = "timing")]
mod clock {
    #[link(wasm_import_module = "env")]
    extern "C" {
        pub fn tick(phase: u32);
    }
}
#[inline(always)]
fn tick(_phase: u32) {
    #[cfg(feature = "timing")]
    unsafe {
        clock::tick(_phase)
    }
}

// ------------------------------------------------------------------ memory: one arena, reset per case
//
// A bump allocator: memory grows in large steps (few memory.grow calls), and every case's buffers are carved from
// the same place, so the pages one case touched are reused by the next instead of faulting in fresh ones.

use core::alloc::{GlobalAlloc, Layout};

struct Arena;
static mut BASE: usize = 0;
static mut TOP: usize = 0;
static mut END: usize = 0;
static mut LAST: usize = 0;

const PAGE: usize = 65536;
const STEP: usize = 32 << 20;

unsafe fn arena_room(e: usize) -> bool {
    if e <= END {
        return true;
    }
    let pages = ((e - END).max(STEP) + PAGE - 1) / PAGE;
    if core::arch::wasm32::memory_grow(0, pages) == usize::MAX {
        return false;
    }
    END += pages * PAGE;
    true
}

extern "C" {
    /// The linker's start of the heap: the module's memory above its data and stack.
    static __heap_base: u8;
}

unsafe fn arena_reset_all() {
    if BASE == 0 {
        // The module declares all the memory a run needs up front (--initial-memory, .cargo/config.toml), so the
        // arena starts at the heap base and memory.grow, and the GC V8 runs on external memory growth, is avoided.
        BASE = (core::ptr::addr_of!(__heap_base) as usize + 15) & !15;
        END = core::arch::wasm32::memory_size(0) * PAGE;
    }
    TOP = BASE;
    LAST = 0;
}

unsafe impl GlobalAlloc for Arena {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if BASE == 0 {
            arena_reset_all();
        }
        let a = l.align();
        let p = (TOP + a - 1) & !(a - 1);
        let e = p + l.size();
        if !arena_room(e) {
            return core::ptr::null_mut();
        }
        TOP = e;
        LAST = p;
        p as *mut u8
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if p as usize == LAST && LAST + l.size() == TOP {
            TOP = LAST;
            LAST = 0;
        }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        if p as usize == LAST && LAST + l.size() == TOP {
            if !arena_room(LAST + new) {
                return core::ptr::null_mut();
            }
            TOP = LAST + new;
            return p;
        }
        let q = self.alloc(Layout::from_size_align_unchecked(new, l.align()));
        if !q.is_null() {
            core::ptr::copy_nonoverlapping(p, q, l.size().min(new));
        }
        q
    }
}

#[global_allocator]
static ALLOC: Arena = Arena;

static mut INPUT: Vec<u8> = Vec::new();
static mut OUTPUT: Vec<u8> = Vec::new();

/// Room for `len` input bytes; returns where JavaScript writes them. Starts the arena afresh: nothing an earlier
/// call allocated is used again.
#[no_mangle]
pub extern "C" fn input_ptr(len: usize) -> *mut u8 {
    unsafe {
        arena_reset_all();
        let mut v: Vec<u8> = Vec::with_capacity(len + 64);
        v.set_len(len + 64);
        core::ptr::write_bytes(v.as_mut_ptr().add(len), b' ', 64);
        let p = v.as_mut_ptr();
        core::ptr::write(core::ptr::addr_of_mut!(INPUT), v);
        p
    }
}

#[no_mangle]
pub extern "C" fn output_ptr() -> *const u8 {
    unsafe { (*core::ptr::addr_of!(OUTPUT)).as_ptr() }
}

/// Answers every case of the cases.json bytes at input_ptr; returns the length of answers.json at output_ptr.
#[no_mangle]
pub extern "C" fn solve(len: usize) -> usize {
    unsafe {
        // Room for answers about a quarter of the input's size and more; answer() moves the output to a larger
        // block in the rare case one would not fit (and the next cases' arena then starts above that block).
        core::ptr::write(core::ptr::addr_of_mut!(OUTPUT), Vec::with_capacity(len / 2 + (1 << 20)));
        let input = &*core::ptr::addr_of!(INPUT);
        let out = &mut *core::ptr::addr_of_mut!(OUTPUT);
        tick(0);
        let cases = parse_cases(&input[..len]);
        tick(1);
        let mut mark = TOP;
        out.push(b'[');
        for (i, c) in cases.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.push(b'"');
            TOP = mark;
            LAST = 0;
            let mut w = Work::new();
            w.answer(input, c.0, c.1, c.2, c.3, out);
            core::mem::forget(w);
            let end = out.as_ptr() as usize + out.capacity();
            if end > mark {
                mark = end;
            }
            out.push(b'"');
        }
        out.push(b']');
        out.len()
    }
}

// ------------------------------------------------------------------ SIMD scanning

use core::arch::wasm32::*;

/// The first i >= from with b[i] == '\\' or b[i] == '"' (b is padded: reads up to 16 bytes past the end are safe).
#[inline(always)]
fn next_special(b: &[u8], mut i: usize) -> usize {
    unsafe {
        let bs = u8x16_splat(b'\\');
        let q = u8x16_splat(b'"');
        let p = b.as_ptr();
        loop {
            let v = v128_load(p.add(i) as *const v128);
            let m = u8x16_bitmask(v128_or(u8x16_eq(v, bs), u8x16_eq(v, q)));
            if m != 0 {
                return i + m.trailing_zeros() as usize;
            }
            i += 16;
        }
    }
}

/// The first i >= from with b[i] == '\\' (or `end` if none before it; b is padded).
#[inline(always)]
fn next_backslash(b: &[u8], mut i: usize, end: usize) -> usize {
    unsafe {
        let bs = u8x16_splat(b'\\');
        let p = b.as_ptr();
        while i < end {
            let v = v128_load(p.add(i) as *const v128);
            let m = u8x16_bitmask(u8x16_eq(v, bs));
            if m != 0 {
                let j = i + m.trailing_zeros() as usize;
                return if j < end { j } else { end };
            }
            i += 16;
        }
        end
    }
}

// ------------------------------------------------------------------ JSON scanning

struct Sc<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Sc<'a> {
    #[inline]
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }
    #[inline]
    fn peek(&self) -> u8 {
        if self.i < self.b.len() {
            self.b[self.i]
        } else {
            0
        }
    }
    /// A string at i (on its opening quote): its escaped content's span; i moves past the closing quote.
    fn string(&mut self) -> (usize, usize) {
        self.i += 1;
        let s = self.i;
        let b = self.b;
        loop {
            self.i = next_special(b, self.i);
            if b[self.i] == b'"' {
                break;
            }
            self.i += 2;
        }
        let e = self.i;
        self.i += 1;
        (s, e)
    }
    fn skip_value(&mut self) {
        self.ws();
        match self.peek() {
            b'"' => {
                self.string();
            }
            b'{' | b'[' => {
                let mut depth = 0usize;
                loop {
                    let c = self.b[self.i];
                    if c == b'"' {
                        self.string();
                        continue;
                    }
                    self.i += 1;
                    if c == b'{' || c == b'[' {
                        depth += 1;
                    } else if c == b'}' || c == b']' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
            }
            _ => {
                while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b'}' | b']') {
                    self.i += 1;
                }
            }
        }
    }
    fn key_is(&self, k: (usize, usize), name: &[u8]) -> bool {
        &self.b[k.0..k.1] == name
    }
}

/// Each case's old and new text, as escaped spans: (old_start, old_end, new_start, new_end).
fn parse_cases(b: &[u8]) -> Vec<(usize, usize, usize, usize)> {
    let mut sc = Sc { b, i: 0 };
    let mut out = Vec::new();
    sc.ws();
    sc.i += 1; // [
    loop {
        sc.ws();
        if sc.peek() == b']' || sc.i >= b.len() {
            break;
        }
        if sc.peek() == b',' {
            sc.i += 1;
            continue;
        }
        // one case object
        let mut old = (0, 0);
        let mut new = (0, 0);
        sc.i += 1; // {
        loop {
            sc.ws();
            let c = sc.peek();
            if c == b'}' {
                sc.i += 1;
                break;
            }
            if c == b',' {
                sc.i += 1;
                continue;
            }
            let k = sc.string();
            sc.ws();
            sc.i += 1; // :
            sc.ws();
            if sc.key_is(k, b"input") && sc.peek() == b'{' {
                sc.i += 1;
                loop {
                    sc.ws();
                    let c = sc.peek();
                    if c == b'}' {
                        sc.i += 1;
                        break;
                    }
                    if c == b',' {
                        sc.i += 1;
                        continue;
                    }
                    let k2 = sc.string();
                    sc.ws();
                    sc.i += 1;
                    sc.ws();
                    if sc.peek() == b'"' && (sc.key_is(k2, b"old") || sc.key_is(k2, b"new")) {
                        let s = sc.string();
                        if sc.key_is(k2, b"old") {
                            old = s;
                        } else {
                            new = s;
                        }
                    } else {
                        sc.skip_value();
                    }
                }
            } else {
                sc.skip_value();
            }
        }
        out.push((old.0, old.1, new.0, new.1));
    }
    out
}

// ------------------------------------------------------------------ lines and ids

/// Cut an escaped span into lines: each line's content span (without its `\n`) and whether it had one.
fn cut_lines(b: &[u8], s: usize, e: usize, starts: &mut Vec<u32>, ends: &mut Vec<u32>, nl: &mut Vec<u8>) {
    starts.clear();
    ends.clear();
    nl.clear();
    let mut ls = s;
    let mut i = s;
    loop {
        i = next_backslash(b, i, e);
        if i >= e {
            break;
        }
        if b[i + 1] == b'n' {
            starts.push(ls as u32);
            ends.push(i as u32);
            nl.push(1);
            i += 2;
            ls = i;
        } else {
            i += 2;
        }
    }
    if ls < e {
        starts.push(ls as u32);
        ends.push(e as u32);
        nl.push(0);
    }
}

#[inline(always)]
fn load8(p: *const u8) -> u64 {
    unsafe { core::ptr::read_unaligned(p as *const u64) }
}

/// A hash of a line's bytes (b is padded, so reading 8 bytes from any line start is safe).
#[inline(always)]
fn hash_line(b: &[u8], s: usize, e: usize, flag: u8) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let len = e - s;
    let p = b.as_ptr();
    let h = if len >= 8 {
        let a = load8(unsafe { p.add(s) });
        let c = load8(unsafe { p.add(e - 8) });
        let m = load8(unsafe { p.add(s + (len >> 1) - 4) });
        (a.wrapping_mul(K) ^ c.rotate_left(23)).wrapping_add(m.wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
    } else if len == 0 {
        0
    } else {
        (load8(unsafe { p.add(s) }) & (u64::MAX >> (64 - 8 * len))).wrapping_mul(K)
    };
    let h = h ^ ((len as u64) << 40) ^ ((flag as u64) << 63);
    let h = (h ^ (h >> 29)).wrapping_mul(K);
    h ^ (h >> 32)
}

/// Whether two packed lines, (start << 32) | (nl << 31) | end, are the same bytes and the same ending.
#[inline(always)]
fn same_line(b: &[u8], x: u64, y: u64) -> bool {
    let (xs, xe) = ((x >> 32) as usize, (x as u32 & 0x7fff_ffff) as usize);
    let (ys, ye) = ((y >> 32) as usize, (y as u32 & 0x7fff_ffff) as usize);
    let len = xe - xs;
    if (x as u32 >> 31) != (y as u32 >> 31) || len != ye - ys {
        return false;
    }
    let p = b.as_ptr();
    unsafe {
        if len < 8 {
            if len == 0 {
                return true;
            }
            let m = u64::MAX >> (64 - 8 * len);
            return (load8(p.add(xs)) ^ load8(p.add(ys))) & m == 0;
        }
        let mut i = 0;
        while i + 8 <= len {
            if load8(p.add(xs + i)) != load8(p.add(ys + i)) {
                return false;
            }
            i += 8;
        }
        load8(p.add(xe - 8)) == load8(p.add(ye - 8))
    }
}

struct Work {
    a_s: Vec<u32>,
    a_e: Vec<u32>,
    a_nl: Vec<u8>,
    b_s: Vec<u32>,
    b_e: Vec<u32>,
    b_nl: Vec<u8>,
    table: Vec<u64>, // (tag << 32) | (id + 1), 0 empty
    rep: Vec<u64>, // per id: its first line, (start << 32) | (nl << 31) | end
    v: Vec<i32>,
    level_lo: Vec<i32>,
    level_start: Vec<u32>,
    dv: Vec<i32>,
}

impl Work {
    fn new() -> Work {
        Work {
            a_s: Vec::new(),
            a_e: Vec::new(),
            a_nl: Vec::new(),
            b_s: Vec::new(),
            b_e: Vec::new(),
            b_nl: Vec::new(),
            table: Vec::new(),
            rep: Vec::new(),
            v: Vec::new(),
            level_lo: Vec::new(),
            level_start: Vec::new(),
            dv: Vec::new(),
        }
    }

    /// The id of line (s, e, nl) of bytes b.
    #[inline(always)]
    fn id_of(&mut self, b: &[u8], s: u32, e: u32, nl: u8, mask: usize) -> u32 {
        let h = hash_line(b, s as usize, e as usize, nl);
        let tag = h >> 32;
        let mut p = (h as usize) & mask;
        let key = ((s as u64) << 32) | (e as u64) | ((nl as u64) << 31);
        loop {
            let t = unsafe { *self.table.get_unchecked(p) };
            if t == 0 {
                let id = self.rep.len() as u32;
                self.rep.push(key);
                unsafe { *self.table.get_unchecked_mut(p) = (tag << 32) | (id as u64 + 1) };
                return id;
            }
            if (t >> 32) == tag {
                let id = (t as u32) - 1;
                let r = unsafe { *self.rep.get_unchecked(id as usize) };
                if same_line(b, r, key) {
                    return id;
                }
            }
            p = (p + 1) & mask;
        }
    }

    fn answer(&mut self, b: &[u8], os: usize, oe: usize, ns: usize, ne: usize, out: &mut Vec<u8>) {
        let mut a_s = core::mem::take(&mut self.a_s);
        let mut a_e = core::mem::take(&mut self.a_e);
        let mut a_nl = core::mem::take(&mut self.a_nl);
        let mut b_s = core::mem::take(&mut self.b_s);
        let mut b_e = core::mem::take(&mut self.b_e);
        let mut b_nl = core::mem::take(&mut self.b_nl);
        tick(10);
        cut_lines(b, os, oe, &mut a_s, &mut a_e, &mut a_nl);
        cut_lines(b, ns, ne, &mut b_s, &mut b_e, &mut b_nl);
        tick(2);
        let n = a_s.len();
        let m = b_s.len();

        // ids
        let mut cap = 1024usize;
        while cap < 2 * (n + m) {
            cap <<= 1;
        }
        self.table.clear();
        self.table.resize(cap, 0);
        self.rep.clear();
        self.rep.reserve(n + m);
        let mask = cap - 1;
        let mut ia: Vec<u32> = Vec::with_capacity(n);
        for i in 0..n {
            let id = self.id_of(b, a_s[i], a_e[i], a_nl[i], mask);
            ia.push(id);
        }
        let mut ib: Vec<u32> = Vec::with_capacity(m);
        for j in 0..m {
            let id = self.id_of(b, b_s[j], b_e[j], b_nl[j], mask);
            ib.push(id);
        }

        tick(3);
        // the common prefix, then the common suffix of what is left
        let mut prefix = 0;
        while prefix < n && prefix < m && ia[prefix] == ib[prefix] {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix < n - prefix && suffix < m - prefix && ia[n - 1 - suffix] == ib[m - 1 - suffix] {
            suffix += 1;
        }
        let nn = n - prefix - suffix;
        let mm = m - prefix - suffix;
        let am = &ia[prefix..prefix + nn];
        let bm = &ib[prefix..prefix + mm];

        // kept stretches of the middle (x, y, len) in middle coordinates
        let keeps_mid = self.middle(am, bm);

        tick(6);
        // kept stretches in whole-text coordinates
        let mut keeps: Vec<(u32, u32, u32)> = Vec::with_capacity(keeps_mid.len() + 2);
        if prefix > 0 {
            keeps.push((0, 0, prefix as u32));
        }
        for &(x, y, l) in keeps_mid.iter() {
            keeps.push((x + prefix as u32, y + prefix as u32, l));
        }
        if suffix > 0 {
            keeps.push(((n - suffix) as u32, (m - suffix) as u32, suffix as u32));
        }

        // change runs (o, p, dels, ins)
        let mut ch: Vec<(u32, u32, u32, u32)> = Vec::new();
        let (mut o, mut p) = (0u32, 0u32);
        let (mut deleted, mut inserted) = (0u32, 0u32);
        for &(x, y, l) in keeps.iter() {
            if x > o || y > p {
                ch.push((o, p, x - o, y - p));
                deleted += x - o;
                inserted += y - p;
            }
            o = x + l;
            p = y + l;
        }
        if (n as u32) > o || (m as u32) > p {
            ch.push((o, p, n as u32 - o, m as u32 - p));
            deleted += n as u32 - o;
            inserted += m as u32 - p;
        }

        // hunks: runs at most 6 kept lines apart share one
        let mut hs: Vec<(usize, usize)> = Vec::new();
        for c in 0..ch.len() {
            if c > 0 && ch[c].0 - (ch[c - 1].0 + ch[c - 1].2) <= 6 {
                hs.last_mut().unwrap().1 = c;
            } else {
                hs.push((c, c));
            }
        }

        // Room for this answer (and the few bytes around it): each old line at most once, each new line at most
        // once, each with an op byte, its escaped newline and a possible "%" line, plus the header and hunk lines.
        let need = (oe - os) + (ne - ns) + 6 * (n + m) + 64 * hs.len() + 160;
        if out.capacity() - out.len() < need {
            let mut moved: Vec<u8> = Vec::with_capacity((2 * out.capacity()).max(out.len() + need));
            moved.extend_from_slice(out);
            *out = moved;
        }
        out.extend_from_slice(b"makefun-diff/1 old=");
        push_num(out, n as u32);
        out.extend_from_slice(b" new=");
        push_num(out, m as u32);
        out.extend_from_slice(b" hunks=");
        push_num(out, hs.len() as u32);
        out.extend_from_slice(b" deleted=");
        push_num(out, deleted);
        out.extend_from_slice(b" inserted=");
        push_num(out, inserted);
        out.extend_from_slice(b"\\n");
        let n32 = n as u32;
        for &(f, l) in hs.iter() {
            let (fo, fp, _, _) = ch[f];
            let (lo, lp, ld, li) = ch[l];
            let old_start = if fo > 3 { fo - 3 } else { 0 };
            let new_start = fp - (fo - old_start);
            let rest = n32 - (lo + ld);
            let after = if rest < 3 { rest } else { 3 };
            let old_end = lo + ld + after;
            let new_end = lp + li + after;
            out.push(b'@');
            out.push(b' ');
            push_num(out, old_start + 1);
            out.push(b' ');
            push_num(out, old_end - old_start);
            out.push(b' ');
            push_num(out, new_start + 1);
            out.push(b' ');
            push_num(out, new_end - new_start);
            out.extend_from_slice(b"\\n");
            let mut at = old_start;
            for c in f..=l {
                let (co, cp, cd, ci) = ch[c];
                while at < co {
                    put_line(out, b, b'=', a_s[at as usize], a_e[at as usize], a_nl[at as usize]);
                    at += 1;
                }
                for i in 0..cd {
                    let q = (co + i) as usize;
                    put_line(out, b, b'-', a_s[q], a_e[q], a_nl[q]);
                }
                for i in 0..ci {
                    let q = (cp + i) as usize;
                    put_line(out, b, b'+', b_s[q], b_e[q], b_nl[q]);
                }
                at = co + cd;
            }
            while at < old_end {
                put_line(out, b, b'=', a_s[at as usize], a_e[at as usize], a_nl[at as usize]);
                at += 1;
            }
        }

        tick(7);
        self.a_s = a_s;
        self.a_e = a_e;
        self.a_nl = a_nl;
        self.b_s = b_s;
        self.b_e = b_e;
        self.b_nl = b_nl;
    }

    /// The kept stretches of the reference's edit script of A into B (the middle, after prefix and suffix).
    fn middle(&mut self, am: &[u32], bm: &[u32]) -> Vec<(u32, u32, u32)> {
        let nn = am.len();
        let mm = bm.len();
        let ids = self.rep.len();
        let mut cnt_a = vec![0u32; ids];
        let mut cnt_b = vec![0u32; ids];
        for &v in am {
            cnt_a[v as usize] += 1;
        }
        for &v in bm {
            cnt_b[v as usize] += 1;
        }
        // lines on one side only are set aside
        let mut xa: Vec<u32> = Vec::with_capacity(nn);
        let mut a2: Vec<u32> = Vec::with_capacity(nn);
        for (i, &v) in am.iter().enumerate() {
            if cnt_b[v as usize] > 0 {
                xa.push(i as u32);
                a2.push(v);
            }
        }
        let mut xb: Vec<u32> = Vec::with_capacity(mm);
        let mut b2: Vec<u32> = Vec::with_capacity(mm);
        for (j, &v) in bm.iter().enumerate() {
            if cnt_a[v as usize] > 0 {
                xb.push(j as u32);
                b2.push(v);
            }
        }
        let n2 = a2.len();
        let m2 = b2.len();
        tick(8);

        // pairs of lines unique to both texts, and the longest increasing chain starting at each
        let mut pos_a = vec![0u32; ids];
        for (i, &v) in a2.iter().enumerate() {
            pos_a[v as usize] = i as u32;
        }
        let mut pj = vec![-1i32; n2];
        for (j, &v) in b2.iter().enumerate() {
            if cnt_a[v as usize] == 1 && cnt_b[v as usize] == 1 {
                pj[pos_a[v as usize] as usize] = j as i32;
            }
        }
        let mut tails = vec![0i32; n2 + 1];
        let mut tl = 0usize;
        let mut lx = vec![0i32; n2 + 1];
        let mut fy = vec![0i32; m2 + 1];
        for i in (0..n2).rev() {
            lx[i] = lx[i + 1];
            let j = pj[i];
            if j < 0 {
                continue;
            }
            let (mut l, mut r) = (0usize, tl);
            while l < r {
                let mid = (l + r) >> 1;
                if tails[mid] > j {
                    l = mid + 1;
                } else {
                    r = mid;
                }
            }
            if l == tl {
                tails[tl] = j;
                tl += 1;
            } else if tails[l] < j {
                tails[l] = j;
            }
            let f = (l + 1) as i32;
            if f > lx[i] {
                lx[i] = f;
            }
            fy[j as usize] = f;
        }
        let mut ly = vec![0i32; m2 + 1];
        for j in (0..m2).rev() {
            ly[j] = if fy[j] > ly[j + 1] { fy[j] } else { ly[j + 1] };
        }
        let mut ra = vec![0i32; n2 + 1];
        for i in (0..n2).rev() {
            ra[i] = ra[i + 1] + if pj[i] < 0 { 1 } else { 0 };
        }
        let mut rb = vec![0i32; m2 + 1];
        for j in (0..m2).rev() {
            rb[j] = rb[j + 1] + if fy[j] == 0 { 1 } else { 0 };
        }

        tick(9);
        // an upper bound: a script keeping a longest chain of unique pairs, each gap edited optimally
        let mut u: i64 = 0;
        {
            let mut need = tl as i32;
            let (mut pi, mut pjj) = (0usize, 0usize);
            for i in 0..n2 {
                if need == 0 {
                    break;
                }
                let j = pj[i];
                if j >= 0 && (j as usize) >= pjj && fy[j as usize] == need {
                    u += self.distance(&a2[pi..i], &b2[pjj..j as usize]) as i64;
                    pi = i + 1;
                    pjj = j as usize + 1;
                    need -= 1;
                }
            }
            u += self.distance(&a2[pi..], &b2[pjj..]) as i64;
        }
        tick(4);
        let hx: Vec<u64> = (0..=n2).map(|i| (lx[i] as u32 as u64) | ((ra[i] as u32 as u64) << 32)).collect();
        let hy: Vec<u64> = (0..=m2).map(|j| (ly[j] as u32 as u64) | ((rb[j] as u32 as u64) << 32)).collect();
        let bounds = Bounds { hx: &hx, hy: &hy };
        let mut snakes = self.search(&a2, &b2, &bounds, u as i32);
        while snakes.is_none() {
            u = u * 2 + 1;
            snakes = self.search(&a2, &b2, &bounds, u as i32);
        }
        let snakes = snakes.unwrap();
        tick(5);

        // map the kept pairs back, merging neighbours into stretches
        let mut res: Vec<(u32, u32, u32)> = Vec::with_capacity(snakes.len());
        for &(x, y, l) in snakes.iter() {
            for q in 0..l {
                let ox = xa[(x + q) as usize];
                let oy = xb[(y + q) as usize];
                if let Some(last) = res.last_mut() {
                    if last.0 + last.2 == ox && last.1 + last.2 == oy {
                        last.2 += 1;
                        continue;
                    }
                }
                res.push((ox, oy, 1));
            }
        }
        res
    }

    /// The edit distance of a and b (plain Myers, distance only).
    fn distance(&mut self, a: &[u32], b: &[u32]) -> i32 {
        let (mut s, mut ea, mut eb) = (0usize, a.len(), b.len());
        while s < ea && s < eb && a[s] == b[s] {
            s += 1;
        }
        while ea > s && eb > s && a[ea - 1] == b[eb - 1] {
            ea -= 1;
            eb -= 1;
        }
        let a = &a[s..ea];
        let b = &b[s..eb];
        let n = a.len() as i32;
        let m = b.len() as i32;
        if n == 0 || m == 0 {
            return n + m;
        }
        let max = n + m;
        let need = (2 * max + 3) as usize;
        if self.dv.len() < need {
            self.dv.resize(need, 0);
        }
        let v = &mut self.dv;
        let off = (max + 1) as usize;
        v[off + 1] = 0;
        for d in 0..=max {
            let mut k = -d;
            while k <= d {
                let ki = (off as i32 + k) as usize;
                let mut x = if k == -d || (k != d && v[ki - 1] < v[ki + 1]) { v[ki + 1] } else { v[ki - 1] + 1 };
                let mut y = x - k;
                while x < n && y < m && a[x as usize] == b[y as usize] {
                    x += 1;
                    y += 1;
                }
                v[ki] = x;
                if x >= n && y >= m {
                    return d;
                }
                k += 2;
            }
        }
        max
    }

    /// The reference's greedy Myers search of a into b, pruned by d + h > u; None when u was too small. Each
    /// level's values are kept for the traceback, two bytes each when every x fits (half the memory to touch).
    fn search(&mut self, a: &[u32], b: &[u32], bd: &Bounds, u: i32) -> Option<Vec<(u32, u32, u32)>> {
        if a.len() < 0xFFFF {
            self.search_t::<u16>(a, b, bd, u)
        } else {
            self.search_t::<i32>(a, b, bd, u)
        }
    }

    fn search_t<T: Cell>(&mut self, a: &[u32], b: &[u32], bd: &Bounds, u: i32) -> Option<Vec<(u32, u32, u32)>> {
        let n = a.len() as i32;
        let m = b.len() as i32;
        let off = (n + m + 2) as usize;
        let vlen = 2 * off + 3;
        // Fresh buffers, the trace allocated last: it is the only one that grows during the search, so the arena
        // extends it in place instead of copying it to a new block each time it fills.
        self.v = vec![DEAD; vlen];
        self.level_lo = Vec::with_capacity(u.max(0) as usize + 2);
        self.level_start = Vec::with_capacity(u.max(0) as usize + 2);
        let mut trace_v: Vec<T> = Vec::with_capacity(1 << 16);
        let v = &mut self.v;
        let trace = &mut trace_v;
        let (hx, hy) = (bd.hx, bd.hy);
        let nm2 = n + m;

        let mut x = 0i32;
        while x < n && x < m && a[x as usize] == b[x as usize] {
            x += 1;
        }
        v[off] = x;
        self.level_lo.push(0);
        self.level_start.push(0);
        trace.push(T::put(x));
        let mut found: i32 = -1;
        let mut found_k: i32 = 0;
        if x >= n && x >= m {
            found = 0;
        }
        let (mut lo, mut hi) = (0i32, 0i32);
        let mut d = 1i32;
        while found < 0 {
            if d > u {
                return None;
            }
            let nlo = lo - 1;
            let nhi = hi + 1;
            trace.reserve(((nhi - nlo) / 2 + 2) as usize);
            self.level_lo.push(nlo);
            self.level_start.push(trace.len() as u32);
            let new_lo;
            let new_hi;
            v[(off as i32 + nlo - 1) as usize] = DEAD;
            v[(off as i32 + nhi + 1) as usize] = DEAD;
            // Every state of the level, unpruned; then the window is trimmed from both ends while d + h > u.
            // Keeping a state that could have been dropped never changes the path (only dropping a state on it
            // could), so the bound is only tested at the edges.
            let base = trace.len();
            let tp = trace.as_mut_ptr();
            let mut t = base;
            let vp = v.as_mut_ptr();
            let (ap, bp) = (a.as_ptr(), b.as_ptr());
            let mut k = nlo;
            while k <= nhi {
                let ki = (off as i32 + k) as usize;
                let (r, ad) = unsafe { (*vp.add(ki - 1), *vp.add(ki + 1)) };
                // DEAD is -1: as u32 it is never below n
                let by_del = if (r as u32) < (n as u32) { r + 1 } else { -2 };
                let by_ins = if ad >= 0 && ad - k - 1 < m { ad } else { -2 };
                let x0 = if by_del >= by_ins { by_del } else { by_ins };
                let mut val = DEAD;
                if x0 >= 0 {
                    let mut x = x0;
                    let mut y = x - k;
                    while x < n && y < m && unsafe { *ap.add(x as usize) == *bp.add(y as usize) } {
                        x += 1;
                        y += 1;
                    }
                    val = x;
                    if (x >= n) & (y >= m) {
                        unsafe {
                            *vp.add(ki) = val;
                            *tp.add(t) = T::put(val);
                        }
                        t += 1;
                        found = d;
                        found_k = k;
                        break;
                    }
                }
                unsafe {
                    *vp.add(ki) = val;
                    *tp.add(t) = T::put(val);
                }
                t += 1;
                k += 2;
            }
            unsafe { trace.set_len(t) };
            if found >= 0 {
                break;
            }
            // trim the window's edges
            let over = |k: i32, x: i32| -> bool {
                if x == DEAD {
                    return true;
                }
                let y = x - k;
                let (px, py) = unsafe { (*hx.get_unchecked(x as usize), *hy.get_unchecked(y as usize)) };
                let (l1, l2) = (px as u32 as i32, py as u32 as i32);
                let (r1, r2) = ((px >> 32) as i32, (py >> 32) as i32);
                let l = if l1 < l2 { l1 } else { l2 };
                let rr = if r1 < r2 { r1 } else { r2 };
                d + (nm2 - x - y - 2 * (l + rr)) > u
            };
            let mut kl = nlo;
            while kl <= nhi {
                let i = base + ((kl - nlo) >> 1) as usize;
                if !over(kl, trace[i].get()) {
                    break;
                }
                trace[i] = T::put(DEAD);
                v[(off as i32 + kl) as usize] = DEAD;
                kl += 2;
            }
            let mut kh = nhi;
            while kh > kl {
                let i = base + ((kh - nlo) >> 1) as usize;
                if !over(kh, trace[i].get()) {
                    break;
                }
                trace[i] = T::put(DEAD);
                v[(off as i32 + kh) as usize] = DEAD;
                kh -= 2;
            }
            new_lo = kl;
            new_hi = if kl <= nhi { kh } else { i32::MIN };
            if found >= 0 {
                break;
            }
            if new_lo > new_hi {
                return None;
            }
            lo = new_lo;
            hi = new_hi;
            d += 1;
        }

        // traceback
        let levels = self.level_lo.len();
        let tlen = trace.len() as u32;
        let at = |d: i32, k: i32| -> i32 {
            let l = self.level_lo[d as usize];
            if k < l || ((k - l) & 1) != 0 {
                return DEAD;
            }
            let i = ((k - l) >> 1) as u32;
            let s = self.level_start[d as usize];
            let e = if (d as usize) + 1 < levels { self.level_start[d as usize + 1] } else { tlen };
            if s + i < e {
                trace[(s + i) as usize].get()
            } else {
                DEAD
            }
        };
        let mut snakes: Vec<(u32, u32, u32)> = Vec::new();
        let mut k = found_k;
        let mut xe = n;
        let mut d = found;
        while d > 0 {
            let r = at(d - 1, k - 1);
            let ad = at(d - 1, k + 1);
            let by_del = if r != DEAD && r < n { r + 1 } else { -2 };
            let by_ins = if ad != DEAD && ad - k - 1 < m { ad } else { -2 };
            let xs = if by_del >= by_ins { by_del } else { by_ins };
            if xe > xs {
                snakes.push((xs as u32, (xs - k) as u32, (xe - xs) as u32));
            }
            if by_del >= by_ins {
                k -= 1;
                xe = r;
            } else {
                k += 1;
                xe = ad;
            }
            d -= 1;
        }
        if xe > 0 {
            snakes.push((0, 0, xe as u32));
        }
        snakes.reverse();
        Some(snakes)
    }
}

/// A traced value: an x, or DEAD.
trait Cell: Copy {
    fn put(v: i32) -> Self;
    fn get(self) -> i32;
}

impl Cell for i32 {
    #[inline(always)]
    fn put(v: i32) -> i32 {
        v
    }
    #[inline(always)]
    fn get(self) -> i32 {
        self
    }
}

impl Cell for u16 {
    #[inline(always)]
    fn put(v: i32) -> u16 {
        v as u16 // DEAD (-1) becomes 0xFFFF, above any x
    }
    #[inline(always)]
    fn get(self) -> i32 {
        if self == 0xFFFF {
            DEAD
        } else {
            self as i32
        }
    }
}

struct Bounds<'a> {
    hx: &'a [u64],
    hy: &'a [u64],
}

#[inline]
fn put_line(out: &mut Vec<u8>, b: &[u8], op: u8, s: u32, e: u32, nl: u8) {
    out.push(op);
    out.extend_from_slice(&b[s as usize..e as usize]);
    if nl != 0 {
        out.extend_from_slice(b"\\n");
    } else {
        out.extend_from_slice(b"\\n%\\n");
    }
}

fn push_num(out: &mut Vec<u8>, mut v: u32) {
    let mut buf = [0u8; 10];
    let mut i = 10;
    if v == 0 {
        out.push(b'0');
        return;
    }
    while v > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    out.extend_from_slice(&buf[i..]);
}

//! Bounds-checked LZO1X decompressor (clean-room, written from the public
//! format description).

struct State<'a> {
    inp: &'a [u8],
    ip: usize,
    out: &'a mut [u8],
    op: usize,
}

impl State<'_> {
    fn need(&self, n: usize) -> bool {
        self.inp.len() - self.ip >= n
    }
    fn room(&self, n: usize) -> bool {
        self.out.len() - self.op >= n
    }
    fn byte(&mut self) -> usize {
        let b = self.inp[self.ip];
        self.ip += 1;
        b as usize
    }
    fn copy_literals(&mut self, n: usize) -> bool {
        if !self.need(n) || !self.room(n) {
            return false;
        }
        self.out[self.op..self.op + n].copy_from_slice(&self.inp[self.ip..self.ip + n]);
        self.ip += n;
        self.op += n;
        true
    }
    fn copy_match(&mut self, dist: usize, len: usize) -> bool {
        if dist == 0 || dist > self.op || !self.room(len) {
            return false;
        }
        // Source and destination may overlap: byte-wise on purpose.
        for _ in 0..len {
            self.out[self.op] = self.out[self.op - dist];
            self.op += 1;
        }
        true
    }
    /// Length extension: zero bytes add 255 each, the final byte adds its value.
    fn extend(&mut self, base: usize, t: &mut usize) -> bool {
        loop {
            if !self.need(1) {
                return false;
            }
            if self.inp[self.ip] != 0 {
                break;
            }
            *t += 255;
            self.ip += 1;
        }
        *t += base + self.byte();
        true
    }
}

/// Decompress one LZO1X stream into `out`. Returns the number of bytes
/// written, or `None` on malformed input or output overrun.
pub fn decompress1x(inp: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut s = State { inp, ip: 0, out, op: 0 };
    macro_rules! check {
        ($e:expr) => {
            if !$e {
                return None;
            }
        };
    }

    check!(s.need(1));
    // Literals following the previous match (0..3), or 4 after a long literal run.
    let mut state = 0usize;
    if s.inp[0] > 17 {
        let t = s.byte() - 17;
        check!(s.copy_literals(t));
        state = t.min(4);
    }

    loop {
        check!(s.need(1));
        let mut t = s.byte();
        let dist;
        let mut len;

        if t < 16 {
            if state == 0 {
                // Literal run.
                if t == 0 {
                    check!(s.extend(15, &mut t));
                }
                check!(s.copy_literals(t + 3));
                state = 4;
                continue;
            }
            check!(s.need(1));
            if state == 4 {
                // 3-byte match, distance 2049..3072
                dist = 1 + 0x800 + (t >> 2) + (s.byte() << 2);
                len = 3;
            } else {
                // 2-byte match, distance 1..1024
                dist = 1 + (t >> 2) + (s.byte() << 2);
                len = 2;
            }
            state = t & 3;
        } else if t >= 64 {
            // M2
            check!(s.need(1));
            dist = 1 + ((t >> 2) & 7) + (s.byte() << 3);
            len = (t >> 5) + 1;
            state = t & 3;
        } else if t >= 32 {
            // M3
            len = t & 31;
            if len == 0 {
                check!(s.extend(31, &mut len));
            }
            len += 2;
            check!(s.need(2));
            let (b0, b1) = (s.byte(), s.byte());
            dist = 1 + (b0 >> 2) + (b1 << 6);
            state = b0 & 3;
        } else {
            // M4 (16..31), or the end-of-stream marker
            len = t & 7;
            if len == 0 {
                check!(s.extend(7, &mut len));
            }
            len += 2;
            check!(s.need(2));
            let (b0, b1) = (s.byte(), s.byte());
            let d = ((t & 8) << 11) + (b0 >> 2) + (b1 << 6);
            state = b0 & 3;
            if d == 0 {
                return Some(s.op); // EOF marker (0x11 0x00 0x00)
            }
            dist = d + 0x4000;
        }
        check!(s.copy_match(dist, len));
        if state != 0 {
            check!(s.copy_literals(state));
        }
    }
}

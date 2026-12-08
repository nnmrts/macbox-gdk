//! `s_lshl<n>_add_u32` with its SCC (from upstream): moved out of
//! `lower.rs`, unchanged, to keep that file under the repository's size
//! limit.

use super::*;

impl Lower<'_> {
    /// `(a << n) + b`, and SCC: set where bits were shifted out or the add
    /// wrapped.
    pub(super) fn lshl_add(&mut self, c: usize, n: u32, a: V, b: V) -> (V, Option<V>) {
        let k = self.s.m.i32(n);
        let t = self.s.m.bin(c, Bin::Shl, a, k);
        let r = self.s.m.bin(c, Bin::Add, t, b);
        let (back, z) = (self.s.m.i32(32 - n), self.s.m.i32(0));
        let out = self.s.m.bin(c, Bin::LShr, a, back);
        let shifted_out = self.s.m.cmp(c, pred::NE, out, z);
        let wrapped = self.s.m.cmp(c, pred::IULT, r, t);
        let scc = self.s.m.bin(c, Bin::Or, shifted_out, wrapped);
        (r, Some(scc))
    }
}

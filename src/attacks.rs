//! Precomputed attack tables.
//!
//! Leaper attacks (pawn/knight/king) are simple lookup arrays. Sliding
//! attacks (bishop/rook/queen) use magic bitboards, with the magic
//! numbers found once at startup.

use crate::bitboard::*;
use crate::types::{Color, Square};
use std::sync::OnceLock;

struct AttackTables {
    knight: [Bitboard; 64],
    king: [Bitboard; 64],
    pawn: [[Bitboard; 64]; 2],
    rook: MagicTable,
    bishop: MagicTable,
}

struct Magic {
    mask: Bitboard,
    magic: u64,
    shift: u32,
    offset: usize,
}

struct MagicTable {
    magics: Vec<Magic>,
    attacks: Vec<Bitboard>,
}

impl MagicTable {
    #[inline]
    fn attacks(&self, sq: Square, occ: Bitboard) -> Bitboard {
        let m = &self.magics[sq.index()];
        let idx = (((occ & m.mask).wrapping_mul(m.magic)) >> m.shift) as usize;
        self.attacks[m.offset + idx]
    }
}

static TABLES: OnceLock<AttackTables> = OnceLock::new();

fn tables() -> &'static AttackTables {
    TABLES.get_or_init(build_tables)
}

/// Force initialization of the attack tables (optional; they are lazily
/// initialized on first use otherwise).
pub fn init() {
    tables();
}

#[inline]
pub fn knight_attacks(sq: Square) -> Bitboard {
    tables().knight[sq.index()]
}

#[inline]
pub fn king_attacks(sq: Square) -> Bitboard {
    tables().king[sq.index()]
}

#[inline]
pub fn pawn_attacks(color: Color, sq: Square) -> Bitboard {
    tables().pawn[color.index()][sq.index()]
}

#[inline]
pub fn bishop_attacks(sq: Square, occ: Bitboard) -> Bitboard {
    tables().bishop.attacks(sq, occ)
}

#[inline]
pub fn rook_attacks(sq: Square, occ: Bitboard) -> Bitboard {
    tables().rook.attacks(sq, occ)
}

#[inline]
pub fn queen_attacks(sq: Square, occ: Bitboard) -> Bitboard {
    bishop_attacks(sq, occ) | rook_attacks(sq, occ)
}

// --- Table construction ---------------------------------------------------

fn build_tables() -> AttackTables {
    let mut knight = [0u64; 64];
    let mut king = [0u64; 64];
    let mut pawn = [[0u64; 64]; 2];

    for sq in 0..64u8 {
        let bb = 1u64 << sq;
        knight[sq as usize] = knight_from(bb);
        king[sq as usize] = king_from(bb);
        // White pawns attack up the board, black pawns attack down.
        pawn[Color::White.index()][sq as usize] =
            ((bb & NOT_FILE_A) << 7) | ((bb & NOT_FILE_H) << 9);
        pawn[Color::Black.index()][sq as usize] =
            ((bb & NOT_FILE_H) >> 7) | ((bb & NOT_FILE_A) >> 9);
    }

    let rook = build_magics(true);
    let bishop = build_magics(false);

    AttackTables {
        knight,
        king,
        pawn,
        rook,
        bishop,
    }
}

fn knight_from(bb: Bitboard) -> Bitboard {
    let l1 = (bb >> 1) & NOT_FILE_H;
    let l2 = (bb >> 2) & !(FILE_G | FILE_H);
    let r1 = (bb << 1) & NOT_FILE_A;
    let r2 = (bb << 2) & !(FILE_A | FILE_B);
    let h1 = l1 | r1;
    let h2 = l2 | r2;
    (h1 << 16) | (h1 >> 16) | (h2 << 8) | (h2 >> 8)
}

fn king_from(bb: Bitboard) -> Bitboard {
    let mut attacks = ((bb & NOT_FILE_A) >> 1) | ((bb & NOT_FILE_H) << 1);
    let row = attacks | bb;
    attacks |= row << 8;
    attacks |= row >> 8;
    attacks
}

/// Directions for slider ray generation: (file delta, rank delta).
const ROOK_DIRS: [(i8, i8); 4] = [(0, 1), (0, -1), (1, 0), (-1, 0)];
const BISHOP_DIRS: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];

/// Attacks along the given directions, stopping at (and including) blockers.
fn slider_attacks(sq: u8, occ: Bitboard, dirs: &[(i8, i8); 4]) -> Bitboard {
    let mut attacks = 0u64;
    let f0 = (sq % 8) as i8;
    let r0 = (sq / 8) as i8;
    for &(df, dr) in dirs {
        let mut f = f0 + df;
        let mut r = r0 + dr;
        while (0..8).contains(&f) && (0..8).contains(&r) {
            let s = (r * 8 + f) as u8;
            attacks |= 1u64 << s;
            if occ & (1u64 << s) != 0 {
                break;
            }
            f += df;
            r += dr;
        }
    }
    attacks
}

/// Relevant occupancy mask: squares along each ray, excluding the final
/// edge square of that ray (a blocker on the edge cannot block anything).
fn slider_mask(sq: u8, dirs: &[(i8, i8); 4]) -> Bitboard {
    let mut mask = 0u64;
    let f0 = (sq % 8) as i8;
    let r0 = (sq / 8) as i8;
    for &(df, dr) in dirs {
        let mut f = f0 + df;
        let mut r = r0 + dr;
        // Include (f, r) only while the next square in this direction is still
        // on the board, which excludes the board's edge square on the ray.
        while (0..8).contains(&f)
            && (0..8).contains(&r)
            && (0..8).contains(&(f + df))
            && (0..8).contains(&(r + dr))
        {
            mask |= 1u64 << (r * 8 + f);
            f += df;
            r += dr;
        }
    }
    mask
}

/// Enumerate the `index`-th subset of the set bits of `mask`.
fn subset(index: usize, mask: Bitboard) -> Bitboard {
    let mut result = 0u64;
    let mut bits = mask;
    let mut i = index;
    while bits != 0 {
        let bit = bits & bits.wrapping_neg();
        bits &= bits - 1;
        if i & 1 != 0 {
            result |= bit;
        }
        i >>= 1;
    }
    result
}

/// Simple deterministic xorshift RNG for magic-number search.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// Sparse random number (few set bits), which makes good magic candidates.
    fn sparse(&mut self) -> u64 {
        self.next() & self.next() & self.next()
    }
}

fn build_magics(rook: bool) -> MagicTable {
    let dirs = if rook { &ROOK_DIRS } else { &BISHOP_DIRS };
    let mut magics: Vec<Magic> = Vec::with_capacity(64);
    let mut attacks: Vec<Bitboard> = Vec::new();
    let mut rng = Rng(0x1234_5678_9abc_def1);

    for sq in 0..64u8 {
        let mask = slider_mask(sq, dirs);
        let bits = popcount(mask);
        let size = 1usize << bits;
        let shift = 64 - bits;

        // Precompute occupancy subsets and their true attacks.
        let mut occupancies = vec![0u64; size];
        let mut references = vec![0u64; size];
        for (i, occ) in occupancies.iter_mut().enumerate() {
            *occ = subset(i, mask);
            references[i] = slider_attacks(sq, *occ, dirs);
        }

        // Find a magic number that produces a collision-free mapping.
        let mut table = vec![0u64; size];
        let magic = loop {
            let candidate = rng.sparse();
            // Reject obviously bad candidates (heuristic; skip it for
            // low-bit masks where 6 top bits are unreachable).
            if bits >= 6 && popcount((mask.wrapping_mul(candidate)) >> 56) < 6 {
                continue;
            }
            for t in table.iter_mut() {
                *t = 0;
            }
            let mut ok = true;
            let mut used = vec![false; size];
            for i in 0..size {
                let idx = ((occupancies[i].wrapping_mul(candidate)) >> shift) as usize;
                if used[idx] && table[idx] != references[i] {
                    ok = false;
                    break;
                }
                used[idx] = true;
                table[idx] = references[i];
            }
            if ok {
                break candidate;
            }
        };

        let offset = attacks.len();
        attacks.extend_from_slice(&table);
        magics.push(Magic {
            mask,
            magic,
            shift,
            offset,
        });
    }

    MagicTable { magics, attacks }
}

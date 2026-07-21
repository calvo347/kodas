//! A UCI chess engine with bitboards, magic move generation, and an
//! alpha-beta search using a tapered PeSTO evaluation.

pub mod attacks;
pub mod bitboard;
pub mod board;
pub mod eval;
pub mod movegen;
pub mod perft;
pub mod search;
pub mod tt;
pub mod types;
pub mod uci;
pub mod zobrist;

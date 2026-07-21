//! Alpha-beta search with iterative deepening.
//!
//! Features: principal-variation search, transposition table, null-move
//! pruning, late-move reductions, check extensions, quiescence search,
//! and MVV-LVA + killer/history move ordering.

use crate::board::Board;
use crate::eval::{evaluate, MATE, MATE_IN_MAX};
use crate::movegen::{generate_captures, generate_legal, MoveList};
use crate::tt::{Bound, TranspositionTable};
use crate::types::{Color, Move, MoveFlag, PieceType};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MAX_PLY: usize = 128;
const INF: i32 = MATE + 1;

/// Constraints on a search invocation.
#[derive(Default, Clone)]
pub struct SearchLimits {
    pub depth: Option<i32>,
    pub movetime: Option<u64>,
    pub wtime: Option<u64>,
    pub btime: Option<u64>,
    pub winc: Option<u64>,
    pub binc: Option<u64>,
    pub movestogo: Option<u64>,
    pub infinite: bool,
}

pub struct Searcher {
    pub tt: TranspositionTable,
    killers: [[Option<Move>; 2]; MAX_PLY],
    history: [[[i32; 64]; 64]; 2],
    nodes: u64,
    start: Instant,
    time_limit: Option<Duration>,
    stop: bool,
    stop_signal: Option<Arc<AtomicBool>>,
}

impl Searcher {
    pub fn new(tt_mb: usize) -> Searcher {
        Searcher {
            tt: TranspositionTable::new(tt_mb),
            killers: [[None; 2]; MAX_PLY],
            history: [[[0; 64]; 64]; 2],
            nodes: 0,
            start: Instant::now(),
            time_limit: None,
            stop: false,
            stop_signal: None,
        }
    }

    /// Attach a shared flag that, when set, aborts the search.
    pub fn set_stop_signal(&mut self, signal: Arc<AtomicBool>) {
        self.stop_signal = Some(signal);
    }

    pub fn new_game(&mut self) {
        self.tt.clear();
        self.killers = [[None; 2]; MAX_PLY];
        self.history = [[[0; 64]; 64]; 2];
    }

    /// Run iterative deepening and return the best move found.
    pub fn search(&mut self, board: &Board, limits: &SearchLimits) -> Option<Move> {
        self.start = Instant::now();
        self.nodes = 0;
        self.stop = false;
        self.time_limit = compute_time_limit(board.side, limits);

        let max_depth = limits.depth.unwrap_or(MAX_PLY as i32 - 1).min(MAX_PLY as i32 - 1);

        let mut board = board.clone();
        let mut best_move: Option<Move> = None;
        let mut last_score = 0;

        for depth in 1..=max_depth {
            let mut alpha = -INF;
            let mut beta = INF;
            // Aspiration windows once we have a stable estimate.
            let mut window = 50;
            if depth >= 4 {
                alpha = last_score - window;
                beta = last_score + window;
            }

            let score = loop {
                let s = self.negamax(&mut board, depth, alpha, beta, 0);
                if self.stop {
                    break s;
                }
                if s <= alpha {
                    alpha = (alpha - window).max(-INF);
                    window *= 2;
                } else if s >= beta {
                    beta = (beta + window).min(INF);
                    window *= 2;
                } else {
                    break s;
                }
            };

            if self.stop && best_move.is_some() {
                break;
            }

            last_score = score;
            if let Some(entry) = self.tt.probe(board.hash) {
                if entry.best.is_some() {
                    best_move = entry.best;
                }
            }

            self.report(&board, depth, score, best_move);

            // Stop early if we found a forced mate or ran out of time.
            if self.out_of_time() {
                break;
            }
            if score.abs() >= MATE_IN_MAX {
                break;
            }
        }

        best_move.or_else(|| {
            let moves = generate_legal(&mut board);
            moves.as_slice().first().copied()
        })
    }

    fn report(&self, board: &Board, depth: i32, score: i32, best: Option<Move>) {
        let elapsed = self.start.elapsed().as_millis().max(1) as u64;
        let nps = self.nodes * 1000 / elapsed;
        let score_str = if score.abs() >= MATE_IN_MAX {
            let mate_in = (MATE - score.abs() + 1) / 2;
            let signed = if score > 0 { mate_in } else { -mate_in };
            format!("mate {}", signed)
        } else {
            format!("cp {}", score)
        };
        let pv = self.collect_pv(board, depth);
        let pv_str: Vec<String> = pv.iter().map(|m| m.to_uci()).collect();
        let _ = best;
        println!(
            "info depth {} score {} nodes {} nps {} time {} pv {}",
            depth,
            score_str,
            self.nodes,
            nps,
            elapsed,
            pv_str.join(" ")
        );
    }

    /// Reconstruct the principal variation from the transposition table.
    fn collect_pv(&self, board: &Board, max_len: i32) -> Vec<Move> {
        let mut pv = Vec::new();
        let mut b = board.clone();
        for _ in 0..max_len {
            let entry = match self.tt.probe(b.hash) {
                Some(e) => e,
                None => break,
            };
            let mv = match entry.best {
                Some(m) => m,
                None => break,
            };
            // Verify the move is legal in this position before following it.
            let legal = generate_legal(&mut b);
            if !legal.as_slice().contains(&mv) {
                break;
            }
            pv.push(mv);
            b.make_move(mv);
            if pv.len() > MAX_PLY {
                break;
            }
        }
        pv
    }

    fn out_of_time(&self) -> bool {
        if let Some(limit) = self.time_limit {
            self.start.elapsed() >= limit
        } else {
            false
        }
    }

    #[inline]
    fn check_stop(&mut self) {
        if let Some(signal) = &self.stop_signal {
            if signal.load(Ordering::Relaxed) {
                self.stop = true;
                return;
            }
        }
        if self.nodes & 2047 == 0 && self.out_of_time() {
            self.stop = true;
        }
    }

    fn negamax(&mut self, board: &mut Board, mut depth: i32, mut alpha: i32, beta: i32, ply: usize) -> i32 {
        self.check_stop();
        if self.stop {
            return 0;
        }

        let root = ply == 0;
        let in_check = board.in_check(board.side);

        // Check extension.
        if in_check {
            depth += 1;
        }

        if depth <= 0 {
            return self.quiescence(board, alpha, beta, ply);
        }

        self.nodes += 1;

        if !root {
            if board.is_draw() {
                return 0;
            }
            // Mate-distance pruning.
            let mate_alpha = alpha.max(-MATE + ply as i32);
            let mate_beta = beta.min(MATE - ply as i32 - 1);
            if mate_alpha >= mate_beta {
                return mate_alpha;
            }
        }

        // Transposition table probe.
        let mut tt_move: Option<Move> = None;
        if let Some(entry) = self.tt.probe(board.hash) {
            tt_move = entry.best;
            if !root && entry.depth >= depth {
                let score = tt_score_from(entry.score, ply);
                match entry.bound {
                    Bound::Exact => return score,
                    Bound::Lower if score >= beta => return score,
                    Bound::Upper if score <= alpha => return score,
                    _ => {}
                }
            }
        }

        let is_pv = beta - alpha > 1;

        // Null-move pruning.
        if !is_pv
            && !in_check
            && depth >= 3
            && has_non_pawn_material(board, board.side)
            && beta.abs() < MATE_IN_MAX
        {
            let r = 2 + depth / 4;
            let undo = board.make_null_move();
            let score = -self.negamax(board, depth - 1 - r, -beta, -beta + 1, ply + 1);
            board.unmake_null_move(undo);
            if self.stop {
                return 0;
            }
            if score >= beta {
                return beta;
            }
        }

        let mut moves = generate_legal(board);
        if moves.len == 0 {
            return if in_check { -MATE + ply as i32 } else { 0 };
        }

        self.order_moves(board, &mut moves, tt_move, ply);

        let mut best_score = -INF;
        let mut best_move: Option<Move> = None;
        let mut bound = Bound::Upper;
        let original_alpha = alpha;

        for (move_count, &mv) in moves.as_slice().iter().enumerate() {
            let is_quiet = !mv.is_capture() && mv.promotion().is_none();

            let undo = board.make_move(mv);
            let gives_check = board.in_check(board.side);

            let mut score;
            if move_count == 0 {
                score = -self.negamax(board, depth - 1, -beta, -alpha, ply + 1);
            } else {
                // Late-move reduction for quiet, late moves.
                let mut reduction = 0;
                if depth >= 3 && move_count >= 3 && is_quiet && !in_check && !gives_check {
                    reduction = 1 + (move_count >= 6) as i32;
                    if is_pv {
                        reduction -= 1;
                    }
                    reduction = reduction.clamp(0, depth - 2);
                }

                score = -self.negamax(board, depth - 1 - reduction, -alpha - 1, -alpha, ply + 1);
                // Re-search at full depth if the reduced search beat alpha.
                if score > alpha && reduction > 0 {
                    score = -self.negamax(board, depth - 1, -alpha - 1, -alpha, ply + 1);
                }
                // PVS re-search with full window.
                if score > alpha && score < beta {
                    score = -self.negamax(board, depth - 1, -beta, -alpha, ply + 1);
                }
            }

            board.unmake_move(mv, undo);

            if self.stop {
                return 0;
            }

            if score > best_score {
                best_score = score;
                best_move = Some(mv);
            }

            if score > alpha {
                alpha = score;
                bound = Bound::Exact;
            }

            if alpha >= beta {
                bound = Bound::Lower;
                if is_quiet {
                    self.update_killers(mv, ply);
                    self.update_history(board.side, mv, depth);
                }
                break;
            }
        }

        let stored = if bound == Bound::Upper {
            original_alpha
        } else {
            best_score
        };
        self.tt.store(board.hash, depth, tt_score_to(stored, ply), bound, best_move);

        best_score
    }

    fn quiescence(&mut self, board: &mut Board, mut alpha: i32, beta: i32, ply: usize) -> i32 {
        self.check_stop();
        if self.stop {
            return 0;
        }
        self.nodes += 1;

        let stand_pat = evaluate(board);
        if stand_pat >= beta {
            return beta;
        }
        if stand_pat > alpha {
            alpha = stand_pat;
        }

        if ply >= MAX_PLY - 1 {
            return stand_pat;
        }

        let mut moves = generate_captures(board);
        self.order_captures(board, &mut moves);

        for &mv in moves.as_slice() {
            let undo = board.make_move(mv);
            let score = -self.quiescence(board, -beta, -alpha, ply + 1);
            board.unmake_move(mv, undo);

            if self.stop {
                return 0;
            }
            if score >= beta {
                return beta;
            }
            if score > alpha {
                alpha = score;
            }
        }

        alpha
    }

    // --- Move ordering --------------------------------------------------

    fn order_moves(&self, board: &Board, moves: &mut MoveList, tt_move: Option<Move>, ply: usize) {
        let killers = self.killers[ply];
        let side = board.side.index();
        moves.as_mut_slice().sort_by_key(|&mv| {
            let score: i32;
            if Some(mv) == tt_move {
                score = 1_000_000;
            } else if mv.is_capture() {
                score = 100_000 + mvv_lva(board, mv);
            } else if let Some(pt) = mv.promotion() {
                score = 90_000 + piece_value(pt);
            } else if Some(mv) == killers[0] {
                score = 80_000;
            } else if Some(mv) == killers[1] {
                score = 79_000;
            } else {
                score = self.history[side][mv.from.index()][mv.to.index()];
            }
            -score // sort descending
        });
    }

    fn order_captures(&self, board: &Board, moves: &mut MoveList) {
        moves
            .as_mut_slice()
            .sort_by_key(|&mv| -(mvv_lva(board, mv) + mv.promotion().map_or(0, piece_value)));
    }

    fn update_killers(&mut self, mv: Move, ply: usize) {
        if self.killers[ply][0] != Some(mv) {
            self.killers[ply][1] = self.killers[ply][0];
            self.killers[ply][0] = Some(mv);
        }
    }

    fn update_history(&mut self, color: Color, mv: Move, depth: i32) {
        let entry = &mut self.history[color.index()][mv.from.index()][mv.to.index()];
        *entry += depth * depth;
        if *entry > 1_000_000 {
            // Prevent unbounded growth from dominating ordering.
            for from in self.history[color.index()].iter_mut() {
                for v in from.iter_mut() {
                    *v /= 2;
                }
            }
        }
    }
}

fn mvv_lva(board: &Board, mv: Move) -> i32 {
    let victim = match mv.flag {
        MoveFlag::EnPassant => PieceType::Pawn,
        _ => match board.piece_on(mv.to) {
            Some(p) => p.kind,
            None => return 0,
        },
    };
    let attacker = board.piece_on(mv.from).map(|p| p.kind).unwrap_or(PieceType::King);
    piece_value(victim) * 16 - piece_value(attacker)
}

fn piece_value(pt: PieceType) -> i32 {
    match pt {
        PieceType::Pawn => 100,
        PieceType::Knight => 320,
        PieceType::Bishop => 330,
        PieceType::Rook => 500,
        PieceType::Queen => 900,
        PieceType::King => 20000,
    }
}

fn has_non_pawn_material(board: &Board, color: Color) -> bool {
    board.pieces_of(color, PieceType::Knight) != 0
        || board.pieces_of(color, PieceType::Bishop) != 0
        || board.pieces_of(color, PieceType::Rook) != 0
        || board.pieces_of(color, PieceType::Queen) != 0
}

/// Adjust a mate score for storage in the TT (make it relative to the node).
fn tt_score_to(score: i32, ply: usize) -> i32 {
    if score >= MATE_IN_MAX {
        score + ply as i32
    } else if score <= -MATE_IN_MAX {
        score - ply as i32
    } else {
        score
    }
}

/// Reverse of `tt_score_to` when reading from the TT.
fn tt_score_from(score: i32, ply: usize) -> i32 {
    if score >= MATE_IN_MAX {
        score - ply as i32
    } else if score <= -MATE_IN_MAX {
        score + ply as i32
    } else {
        score
    }
}

fn compute_time_limit(side: Color, limits: &SearchLimits) -> Option<Duration> {
    if limits.infinite {
        return None;
    }
    if let Some(mt) = limits.movetime {
        return Some(Duration::from_millis(mt.saturating_sub(5).max(1)));
    }
    let (time, inc) = match side {
        Color::White => (limits.wtime, limits.winc.unwrap_or(0)),
        Color::Black => (limits.btime, limits.binc.unwrap_or(0)),
    };
    let time = time?;
    let moves_to_go = limits.movestogo.unwrap_or(30).max(1);
    // Allocate a fraction of remaining time plus part of the increment,
    // leaving a small safety margin.
    let alloc = time / moves_to_go + inc / 2;
    let alloc = alloc.min(time.saturating_sub(20)).max(5);
    Some(Duration::from_millis(alloc))
}

//! UCI protocol front-end.
//!
//! Stdin is parsed on the main thread; searching happens on a dedicated
//! worker thread so that `stop` can interrupt an ongoing search.

use crate::board::Board;
use crate::perft::perft_divide;
use crate::search::{SearchLimits, Searcher};
use crate::types::{Move, PieceType, Square};
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;

const NAME: &str = "Kodas";
const AUTHOR: &str = "calvo347";
const DEFAULT_TT_MB: usize = 64;

enum Command {
    NewGame,
    Position(Box<Board>),
    Go(SearchLimits),
    Quit,
}

pub fn run() {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<Command>();

    let worker_stop = Arc::clone(&stop);
    let worker = thread::spawn(move || {
        let mut searcher = Searcher::new(DEFAULT_TT_MB);
        searcher.set_stop_signal(Arc::clone(&worker_stop));
        let mut board = Board::startpos();

        while let Ok(cmd) = rx.recv() {
            match cmd {
                Command::NewGame => searcher.new_game(),
                Command::Position(b) => board = *b,
                Command::Go(limits) => {
                    worker_stop.store(false, Ordering::SeqCst);
                    let best = searcher.search(&board, &limits);
                    match best {
                        Some(mv) => println!("bestmove {}", mv.to_uci()),
                        None => println!("bestmove 0000"),
                    }
                    io::stdout().flush().ok();
                }
                Command::Quit => break,
            }
        }
    });

    // Board tracked on the main thread for command parsing (mirrors worker).
    let mut board = Board::startpos();

    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let cmd = tokens.next().unwrap_or("");

        match cmd {
            "uci" => {
                println!("id name {}", NAME);
                println!("id author {}", AUTHOR);
                println!("uciok");
            }
            "isready" => println!("readyok"),
            "ucinewgame" => {
                board = Board::startpos();
                tx.send(Command::NewGame).ok();
            }
            "position" => {
                if let Some(b) = parse_position(line) {
                    board = b.clone();
                    tx.send(Command::Position(Box::new(b))).ok();
                }
            }
            "go" => {
                stop.store(false, Ordering::SeqCst);
                let limits = parse_go(line);
                tx.send(Command::Go(limits)).ok();
            }
            "stop" => stop.store(true, Ordering::SeqCst),
            "perft" => {
                if let Some(d) = tokens.next().and_then(|s| s.parse::<u32>().ok()) {
                    let mut b = board.clone();
                    perft_divide(&mut b, d);
                }
            }
            "d" | "print" => {
                println!("{}", board.to_fen());
            }
            "quit" => {
                stop.store(true, Ordering::SeqCst);
                tx.send(Command::Quit).ok();
                break;
            }
            _ => {} // ignore unknown commands
        }
        io::stdout().flush().ok();
    }

    worker.join().ok();
}

fn parse_position(line: &str) -> Option<Board> {
    let rest = line.strip_prefix("position")?.trim();
    let (mut board, after) = if let Some(after) = rest.strip_prefix("startpos") {
        (Board::startpos(), after.trim())
    } else if let Some(after) = rest.strip_prefix("fen") {
        let after = after.trim();
        // Take everything up to an optional "moves" token as the FEN.
        let (fen, remainder) = match after.find(" moves") {
            Some(idx) => (&after[..idx], &after[idx..]),
            None => (after, ""),
        };
        (Board::from_fen(fen.trim()).ok()?, remainder.trim())
    } else {
        return None;
    };

    if let Some(moves_str) = after.strip_prefix("moves") {
        for mv_str in moves_str.split_whitespace() {
            match find_move(&mut board, mv_str) {
                Some(mv) => {
                    board.make_move(mv);
                }
                None => break,
            }
        }
    }
    Some(board)
}

/// Match a UCI move string (e.g. "e2e4", "e7e8q") to a legal move.
fn find_move(board: &mut Board, s: &str) -> Option<Move> {
    if s.len() < 4 {
        return None;
    }
    let from = Square::from_algebraic(&s[0..2])?;
    let to = Square::from_algebraic(&s[2..4])?;
    let promo = s.as_bytes().get(4).and_then(|&c| match c.to_ascii_lowercase() {
        b'q' => Some(PieceType::Queen),
        b'r' => Some(PieceType::Rook),
        b'b' => Some(PieceType::Bishop),
        b'n' => Some(PieceType::Knight),
        _ => None,
    });

    let legal = crate::movegen::generate_legal(board);
    for &mv in legal.as_slice() {
        if mv.from == from && mv.to == to {
            match (promo, mv.promotion()) {
                (Some(p), Some(q)) if p == q => return Some(mv),
                (None, None) => return Some(mv),
                (None, Some(_)) | (Some(_), None) => continue,
                (Some(_), Some(_)) => continue,
            }
        }
    }
    None
}

fn parse_go(line: &str) -> SearchLimits {
    let mut limits = SearchLimits::default();
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut i = 1;
    while i < tokens.len() {
        let next = |i: usize| tokens.get(i + 1).and_then(|s| s.parse::<u64>().ok());
        match tokens[i] {
            "depth" => {
                limits.depth = next(i).map(|d| d as i32);
                i += 2;
            }
            "movetime" => {
                limits.movetime = next(i);
                i += 2;
            }
            "wtime" => {
                limits.wtime = next(i);
                i += 2;
            }
            "btime" => {
                limits.btime = next(i);
                i += 2;
            }
            "winc" => {
                limits.winc = next(i);
                i += 2;
            }
            "binc" => {
                limits.binc = next(i);
                i += 2;
            }
            "movestogo" => {
                limits.movestogo = next(i);
                i += 2;
            }
            "infinite" => {
                limits.infinite = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    // A bare "go" with no constraints searches until told to stop.
    if limits.depth.is_none()
        && limits.movetime.is_none()
        && limits.wtime.is_none()
        && limits.btime.is_none()
        && !limits.infinite
    {
        limits.infinite = true;
    }
    limits
}

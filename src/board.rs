//! Board state, FEN (de)serialization, and make/unmake move.

use crate::attacks;
use crate::bitboard::*;
use crate::types::*;
use crate::zobrist;

/// Castling-rights bit flags.
pub const CASTLE_WK: u8 = 1;
pub const CASTLE_WQ: u8 = 2;
pub const CASTLE_BK: u8 = 4;
pub const CASTLE_BQ: u8 = 8;

/// State that cannot be reconstructed after a move, saved for unmake.
#[derive(Clone, Copy)]
pub struct Undo {
    pub captured: Option<Piece>,
    pub castling: u8,
    pub en_passant: Option<Square>,
    pub halfmove_clock: u16,
    pub hash: u64,
}

#[derive(Clone)]
pub struct Board {
    /// `pieces[color][piece_type]`
    pub pieces: [[Bitboard; 6]; 2],
    pub color_bb: [Bitboard; 2],
    pub occupancy: Bitboard,
    pub mailbox: [Option<Piece>; 64],
    pub side: Color,
    pub castling: u8,
    pub en_passant: Option<Square>,
    pub halfmove_clock: u16,
    pub fullmove: u16,
    pub hash: u64,
    /// Zobrist hashes of positions reached, for repetition detection.
    pub history: Vec<u64>,
}

impl Board {
    pub fn empty() -> Board {
        Board {
            pieces: [[0; 6]; 2],
            color_bb: [0; 2],
            occupancy: 0,
            mailbox: [None; 64],
            side: Color::White,
            castling: 0,
            en_passant: None,
            halfmove_clock: 0,
            fullmove: 1,
            hash: 0,
            history: Vec::new(),
        }
    }

    pub fn startpos() -> Board {
        Board::from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1").unwrap()
    }

    #[inline]
    pub fn piece_on(&self, sq: Square) -> Option<Piece> {
        self.mailbox[sq.index()]
    }

    #[inline]
    pub fn pieces_of(&self, color: Color, kind: PieceType) -> Bitboard {
        self.pieces[color.index()][kind.index()]
    }

    #[inline]
    pub fn king_square(&self, color: Color) -> Square {
        lsb(self.pieces_of(color, PieceType::King))
    }

    fn add_piece(&mut self, color: Color, kind: PieceType, sq: Square) {
        let bb = sq.bb();
        self.pieces[color.index()][kind.index()] |= bb;
        self.color_bb[color.index()] |= bb;
        self.occupancy |= bb;
        self.mailbox[sq.index()] = Some(Piece::new(color, kind));
        self.hash ^= zobrist::keys().piece_key(color, kind, sq);
    }

    fn remove_piece(&mut self, color: Color, kind: PieceType, sq: Square) {
        let bb = sq.bb();
        self.pieces[color.index()][kind.index()] &= !bb;
        self.color_bb[color.index()] &= !bb;
        self.occupancy &= !bb;
        self.mailbox[sq.index()] = None;
        self.hash ^= zobrist::keys().piece_key(color, kind, sq);
    }

    fn move_piece(&mut self, color: Color, kind: PieceType, from: Square, to: Square) {
        self.remove_piece(color, kind, from);
        self.add_piece(color, kind, to);
    }

    // --- FEN ------------------------------------------------------------

    pub fn from_fen(fen: &str) -> Result<Board, String> {
        let mut board = Board::empty();
        let parts: Vec<&str> = fen.split_whitespace().collect();
        if parts.len() < 4 {
            return Err(format!("invalid FEN: expected at least 4 fields, got {}", parts.len()));
        }

        // 1. Piece placement.
        let mut rank: i32 = 7;
        let mut file: i32 = 0;
        for c in parts[0].chars() {
            match c {
                '/' => {
                    rank -= 1;
                    file = 0;
                }
                '1'..='8' => file += c.to_digit(10).unwrap() as i32,
                _ => {
                    let piece = Piece::from_char(c)
                        .ok_or_else(|| format!("invalid piece char '{}'", c))?;
                    if !(0..8).contains(&file) || !(0..8).contains(&rank) {
                        return Err("FEN placement out of bounds".to_string());
                    }
                    let sq = Square::from_file_rank(file as u8, rank as u8);
                    board.add_piece(piece.color, piece.kind, sq);
                    file += 1;
                }
            }
        }

        // 2. Side to move.
        board.side = match parts[1] {
            "w" => Color::White,
            "b" => Color::Black,
            _ => return Err("invalid side to move".to_string()),
        };

        // 3. Castling rights.
        board.castling = 0;
        if parts[2] != "-" {
            for c in parts[2].chars() {
                match c {
                    'K' => board.castling |= CASTLE_WK,
                    'Q' => board.castling |= CASTLE_WQ,
                    'k' => board.castling |= CASTLE_BK,
                    'q' => board.castling |= CASTLE_BQ,
                    _ => return Err(format!("invalid castling char '{}'", c)),
                }
            }
        }

        // 4. En passant square.
        board.en_passant = if parts[3] == "-" {
            None
        } else {
            Some(Square::from_algebraic(parts[3]).ok_or("invalid en passant square")?)
        };

        // 5/6. Clocks (optional).
        board.halfmove_clock = parts.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
        board.fullmove = parts.get(5).and_then(|s| s.parse().ok()).unwrap_or(1);

        board.hash = board.compute_hash();
        board.history.clear();
        board.history.push(board.hash);
        Ok(board)
    }

    pub fn to_fen(&self) -> String {
        let mut fen = String::new();
        for rank in (0..8).rev() {
            let mut empty = 0;
            for file in 0..8 {
                let sq = Square::from_file_rank(file, rank);
                match self.piece_on(sq) {
                    Some(p) => {
                        if empty > 0 {
                            fen.push_str(&empty.to_string());
                            empty = 0;
                        }
                        fen.push(p.to_char());
                    }
                    None => empty += 1,
                }
            }
            if empty > 0 {
                fen.push_str(&empty.to_string());
            }
            if rank > 0 {
                fen.push('/');
            }
        }
        fen.push(' ');
        fen.push(if self.side == Color::White { 'w' } else { 'b' });
        fen.push(' ');
        if self.castling == 0 {
            fen.push('-');
        } else {
            if self.castling & CASTLE_WK != 0 {
                fen.push('K');
            }
            if self.castling & CASTLE_WQ != 0 {
                fen.push('Q');
            }
            if self.castling & CASTLE_BK != 0 {
                fen.push('k');
            }
            if self.castling & CASTLE_BQ != 0 {
                fen.push('q');
            }
        }
        fen.push(' ');
        match self.en_passant {
            Some(sq) => fen.push_str(&sq.to_string()),
            None => fen.push('-'),
        }
        fen.push_str(&format!(" {} {}", self.halfmove_clock, self.fullmove));
        fen
    }

    fn compute_hash(&self) -> u64 {
        let z = zobrist::keys();
        let mut hash = 0u64;
        for sq in 0..64u8 {
            if let Some(p) = self.mailbox[sq as usize] {
                hash ^= z.piece_key(p.color, p.kind, Square(sq));
            }
        }
        hash ^= z.castling[self.castling as usize];
        if let Some(ep) = self.en_passant {
            hash ^= z.en_passant[ep.file() as usize];
        }
        if self.side == Color::Black {
            hash ^= z.side;
        }
        hash
    }

    // --- Attack queries -------------------------------------------------

    /// Is `sq` attacked by any piece of `color` given the current occupancy?
    pub fn is_attacked(&self, sq: Square, color: Color) -> bool {
        let occ = self.occupancy;
        if attacks::pawn_attacks(color.opponent(), sq) & self.pieces_of(color, PieceType::Pawn) != 0
        {
            return true;
        }
        if attacks::knight_attacks(sq) & self.pieces_of(color, PieceType::Knight) != 0 {
            return true;
        }
        if attacks::king_attacks(sq) & self.pieces_of(color, PieceType::King) != 0 {
            return true;
        }
        let bishops = self.pieces_of(color, PieceType::Bishop) | self.pieces_of(color, PieceType::Queen);
        if attacks::bishop_attacks(sq, occ) & bishops != 0 {
            return true;
        }
        let rooks = self.pieces_of(color, PieceType::Rook) | self.pieces_of(color, PieceType::Queen);
        if attacks::rook_attacks(sq, occ) & rooks != 0 {
            return true;
        }
        false
    }

    #[inline]
    pub fn in_check(&self, color: Color) -> bool {
        self.is_attacked(self.king_square(color), color.opponent())
    }

    // --- Make / unmake --------------------------------------------------

    pub fn make_move(&mut self, mv: Move) -> Undo {
        let z = zobrist::keys();
        let us = self.side;
        let them = us.opponent();
        let from = mv.from;
        let to = mv.to;
        let moving = self.piece_on(from).expect("no piece on origin square");

        let undo = Undo {
            captured: None,
            castling: self.castling,
            en_passant: self.en_passant,
            halfmove_clock: self.halfmove_clock,
            hash: self.hash,
        };
        let mut captured: Option<Piece> = None;

        // Clear previous en-passant hash contribution.
        if let Some(ep) = self.en_passant {
            self.hash ^= z.en_passant[ep.file() as usize];
        }
        self.en_passant = None;

        self.halfmove_clock += 1;
        if moving.kind == PieceType::Pawn {
            self.halfmove_clock = 0;
        }

        match mv.flag {
            MoveFlag::Quiet | MoveFlag::DoublePawnPush => {
                self.move_piece(us, moving.kind, from, to);
                if mv.flag == MoveFlag::DoublePawnPush {
                    let ep_sq = Square(((from.0 as i8 + to.0 as i8) / 2) as u8);
                    self.en_passant = Some(ep_sq);
                    self.hash ^= z.en_passant[ep_sq.file() as usize];
                }
            }
            MoveFlag::Capture => {
                let cap = self.piece_on(to).expect("no piece to capture");
                captured = Some(cap);
                self.halfmove_clock = 0;
                self.remove_piece(them, cap.kind, to);
                self.move_piece(us, moving.kind, from, to);
            }
            MoveFlag::EnPassant => {
                let cap_sq = Square::from_file_rank(to.file(), from.rank());
                captured = Some(Piece::new(them, PieceType::Pawn));
                self.halfmove_clock = 0;
                self.remove_piece(them, PieceType::Pawn, cap_sq);
                self.move_piece(us, PieceType::Pawn, from, to);
            }
            MoveFlag::KingCastle => {
                self.move_piece(us, PieceType::King, from, to);
                let (rook_from, rook_to) = match us {
                    Color::White => (Square(7), Square(5)),
                    Color::Black => (Square(63), Square(61)),
                };
                self.move_piece(us, PieceType::Rook, rook_from, rook_to);
            }
            MoveFlag::QueenCastle => {
                self.move_piece(us, PieceType::King, from, to);
                let (rook_from, rook_to) = match us {
                    Color::White => (Square(0), Square(3)),
                    Color::Black => (Square(56), Square(59)),
                };
                self.move_piece(us, PieceType::Rook, rook_from, rook_to);
            }
            MoveFlag::Promotion(promo) => {
                self.remove_piece(us, PieceType::Pawn, from);
                self.add_piece(us, promo, to);
            }
            MoveFlag::PromotionCapture(promo) => {
                let cap = self.piece_on(to).expect("no piece to capture");
                captured = Some(cap);
                self.halfmove_clock = 0;
                self.remove_piece(them, cap.kind, to);
                self.remove_piece(us, PieceType::Pawn, from);
                self.add_piece(us, promo, to);
            }
        }

        // Update castling rights based on squares touched.
        self.hash ^= z.castling[self.castling as usize];
        self.castling &= castle_rights_mask(from);
        self.castling &= castle_rights_mask(to);
        self.hash ^= z.castling[self.castling as usize];

        // Flip side to move.
        self.side = them;
        self.hash ^= z.side;
        if us == Color::Black {
            self.fullmove += 1;
        }

        let mut undo = undo;
        undo.captured = captured;
        self.history.push(self.hash);
        undo
    }

    pub fn unmake_move(&mut self, mv: Move, undo: Undo) {
        self.history.pop();
        let them = self.side; // side that just moved is the opponent of current
        let us = them.opponent();
        self.side = us;
        if us == Color::Black {
            self.fullmove -= 1;
        }
        let from = mv.from;
        let to = mv.to;

        match mv.flag {
            MoveFlag::Quiet | MoveFlag::DoublePawnPush => {
                let moving = self.piece_on(to).unwrap();
                self.move_piece(us, moving.kind, to, from);
            }
            MoveFlag::Capture => {
                let moving = self.piece_on(to).unwrap();
                self.move_piece(us, moving.kind, to, from);
                if let Some(cap) = undo.captured {
                    self.add_piece(them, cap.kind, to);
                }
            }
            MoveFlag::EnPassant => {
                self.move_piece(us, PieceType::Pawn, to, from);
                let cap_sq = Square::from_file_rank(to.file(), from.rank());
                self.add_piece(them, PieceType::Pawn, cap_sq);
            }
            MoveFlag::KingCastle => {
                self.move_piece(us, PieceType::King, to, from);
                let (rook_from, rook_to) = match us {
                    Color::White => (Square(7), Square(5)),
                    Color::Black => (Square(63), Square(61)),
                };
                self.move_piece(us, PieceType::Rook, rook_to, rook_from);
            }
            MoveFlag::QueenCastle => {
                self.move_piece(us, PieceType::King, to, from);
                let (rook_from, rook_to) = match us {
                    Color::White => (Square(0), Square(3)),
                    Color::Black => (Square(56), Square(59)),
                };
                self.move_piece(us, PieceType::Rook, rook_to, rook_from);
            }
            MoveFlag::Promotion(promo) => {
                self.remove_piece(us, promo, to);
                self.add_piece(us, PieceType::Pawn, from);
            }
            MoveFlag::PromotionCapture(promo) => {
                self.remove_piece(us, promo, to);
                self.add_piece(us, PieceType::Pawn, from);
                if let Some(cap) = undo.captured {
                    self.add_piece(them, cap.kind, to);
                }
            }
        }

        // Restore irreversible state; hash is restored wholesale.
        self.castling = undo.castling;
        self.en_passant = undo.en_passant;
        self.halfmove_clock = undo.halfmove_clock;
        self.hash = undo.hash;
    }

    /// A null move (pass) — used for null-move pruning in search.
    pub fn make_null_move(&mut self) -> Undo {
        let z = zobrist::keys();
        let undo = Undo {
            captured: None,
            castling: self.castling,
            en_passant: self.en_passant,
            halfmove_clock: self.halfmove_clock,
            hash: self.hash,
        };
        if let Some(ep) = self.en_passant {
            self.hash ^= z.en_passant[ep.file() as usize];
        }
        self.en_passant = None;
        self.side = self.side.opponent();
        self.hash ^= z.side;
        self.history.push(self.hash);
        undo
    }

    pub fn unmake_null_move(&mut self, undo: Undo) {
        self.history.pop();
        self.side = self.side.opponent();
        self.castling = undo.castling;
        self.en_passant = undo.en_passant;
        self.halfmove_clock = undo.halfmove_clock;
        self.hash = undo.hash;
    }

    /// Whether the current position has occurred before (repetition) or the
    /// fifty-move rule applies.
    pub fn is_draw(&self) -> bool {
        if self.halfmove_clock >= 100 {
            return true;
        }
        let n = self.history.len();
        if n < 5 {
            return false;
        }
        // Only positions since the last irreversible move can repeat; scan back
        // up to the halfmove clock.
        let mut count = 0;
        let limit = self.halfmove_clock as usize;
        let start = n.saturating_sub(limit + 1);
        for &h in self.history[start..n - 1].iter() {
            if h == self.hash {
                count += 1;
                if count >= 1 {
                    return true;
                }
            }
        }
        false
    }
}

/// Mask applied to castling rights when a piece moves from/to `sq`.
fn castle_rights_mask(sq: Square) -> u8 {
    match sq.0 {
        0 => !CASTLE_WQ,   // a1 rook
        4 => !(CASTLE_WK | CASTLE_WQ), // e1 king
        7 => !CASTLE_WK,   // h1 rook
        56 => !CASTLE_BQ,  // a8 rook
        60 => !(CASTLE_BK | CASTLE_BQ), // e8 king
        63 => !CASTLE_BK,  // h8 rook
        _ => 0xFF,
    }
}

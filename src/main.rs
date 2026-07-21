use kodas::attacks;
use kodas::uci;

fn main() {
    // Build attack/zobrist tables up front so the first search isn't slowed.
    attacks::init();
    uci::run();
}

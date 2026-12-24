//! Pressed keys of one half as a bitmap, one bit per matrix position.

/// Matrix rows of one half.
pub const ROWS: u8 = 4;
/// Matrix columns of one half.
pub const COLS: u8 = 6;

/// A key that went down or up, at its position in the half's own matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChange {
    pub row: u8,
    pub col: u8,
    pub pressed: bool,
}

/// The bitmap bit of a key, or `None` outside the matrix.
pub fn key_bit(row: u8, col: u8) -> Option<u32> {
    (row < ROWS && col < COLS).then(|| 1 << (row * COLS + col))
}

/// The keys that differ between two bitmaps.
pub fn key_changes(old: u32, new: u32) -> impl Iterator<Item = KeyChange> {
    (0..ROWS * COLS)
        .filter(move |bit| (old ^ new) >> bit & 1 == 1)
        .map(move |bit| KeyChange {
            row: bit / COLS,
            col: bit % COLS,
            pressed: new >> bit & 1 == 1,
        })
}

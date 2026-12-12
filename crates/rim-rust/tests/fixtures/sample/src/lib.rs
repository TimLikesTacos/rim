//! Intentional problems for rim-rust's tests. Don't fix them.

pub fn add(a: u32, b: u32) -> u32 {
    let unused = 1;
    return a + b;
}

pub fn unicode() -> usize {
    let s = "日本語"; let also_unused = 2;
    s.len()
}

pub fn truncate(x: u64) -> u32 {
    x as u32
}

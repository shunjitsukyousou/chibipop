//! This module finds an exported function in the memory of another program.

use anyhow::{Context, Result};

/// Returns the address of `name` in the module that is loaded at `base`.
/// `read` copies bytes from the other program.
pub fn find_export(
    base: u64,
    name: &str,
    read: impl Fn(u64, usize) -> Result<Vec<u8>>,
) -> Result<u64> {
    let word = |at: u64| -> Result<u16> {
        Ok(u16::from_le_bytes(read(at, 2)?.try_into().ok().context("short read")?))
    };
    let long = |at: u64| -> Result<u32> {
        Ok(u32::from_le_bytes(read(at, 4)?.try_into().ok().context("short read")?))
    };
    anyhow::ensure!(word(base)? == 0x5A4D, "the module has no DOS header");
    let header = base + u64::from(long(base + 0x3C)?);
    anyhow::ensure!(long(header)? == 0x4550, "the module has no PE header");
    // The directories follow a header whose size depends on the word size.
    let directories = header + 24 + match word(header + 24)? {
        0x10B => 96,
        0x20B => 112,
        other => anyhow::bail!("unknown PE kind {other:#x}"),
    };
    let exports = base + u64::from(long(directories)?);
    let count = long(exports + 24)? as usize;
    anyhow::ensure!(count <= 65536, "the export table is damaged");
    let table = |field: u64| long(exports + field).map(|offset| base + u64::from(offset));
    let (functions, names, ordinals) = (table(28)?, table(32)?, table(36)?);
    let offsets = read(names, count * 4)?;
    for (index, offset) in offsets.as_chunks::<4>().0.iter().enumerate() {
        let text = read(base + u64::from(u32::from_le_bytes(*offset)), name.len() + 1);
        // A name at the end of a page can fail this read. It is not the wanted name.
        if text.is_ok_and(|text| text.split_last() == Some((&0, name.as_bytes()))) {
            let ordinal = word(ordinals + index as u64 * 2)?;
            return Ok(base + u64::from(long(functions + u64::from(ordinal) * 4)?));
        }
    }
    anyhow::bail!("the module does not export {name}")
}

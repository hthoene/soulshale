//! Packed integer arrays in Vanilla's `SimpleBitStorage` layout.
//!
//! Entries never span two words; a word holds `64 / bits` entries, the first in the lowest bits.
//! Words are stored as big-endian bytes, which is the wire layout, so encoding is a plain copy.
#![allow(
    clippy::cast_possible_truncation,
    reason = "bit packing: every narrowing cast takes a value masked or bounded to the target width"
)]

/// One packed 64-bit word, big-endian.
pub type Word = [u8; 8];

#[derive(Clone, Copy)]
struct Divisor {
    per_word: u32,
    magic: u32,
}

/// Exact division by `per_word` for indices below 4096: `i / d == (i * ceil(2^22 / d)) >> 22`,
/// because the rounding error `i * (ceil(2^22 / d) * d - 2^22) < 4096 * 64 < 2^22`.
const MAGIC_SHIFT: u32 = 22;

const DIVISORS: [Divisor; 33] = {
    let mut table = [Divisor {
        per_word: 0,
        magic: 0,
    }; 33];
    let mut bits = 1;
    while bits <= 32 {
        let per_word = 64 / bits;
        table[bits as usize] = Divisor {
            per_word,
            magic: (1u32 << MAGIC_SHIFT).div_ceil(per_word),
        };
        bits += 1;
    }
    table
};

/// Largest index the fast division supports.
pub const MAX_ENTRIES: usize = 4096;

/// Entries per word for `bits` (1..=32).
#[inline]
pub const fn per_word(bits: u8) -> usize {
    64 / bits as usize
}

/// Number of words for `entries` entries of `bits` bits.
#[inline]
pub const fn words_for(entries: usize, bits: u8) -> usize {
    entries.div_ceil(per_word(bits))
}

/// Zeroed storage for `entries` entries of `bits` bits.
pub fn zeroed(entries: usize, bits: u8) -> Box<[Word]> {
    vec![[0u8; 8]; words_for(entries, bits)].into_boxed_slice()
}

#[inline(always)]
fn locate(index: usize, bits: u8) -> (usize, u32) {
    debug_assert!(index < MAX_ENTRIES && (1..=32).contains(&bits));
    let divisor = DIVISORS[usize::from(bits)];
    let index = index as u32;
    let word = ((u64::from(index) * u64::from(divisor.magic)) >> MAGIC_SHIFT) as u32;
    let shift = (index - word * divisor.per_word) * u32::from(bits);
    (word as usize, shift)
}

#[inline]
const fn mask(bits: u8) -> u64 {
    (1u64 << bits) - 1
}

/// Calls `body!(BITS)` with `BITS` a constant equal to `bits` for the common widths (1 to 8:
/// every paletted form), else `fallback`: loops over constant widths unroll per word.
macro_rules! with_const_bits {
    ($bits:expr, $body:ident, $fallback:expr) => {
        match $bits {
            1 => $body!(1),
            2 => $body!(2),
            3 => $body!(3),
            4 => $body!(4),
            5 => $body!(5),
            6 => $body!(6),
            7 => $body!(7),
            8 => $body!(8),
            _ => $fallback,
        }
    };
}

/// Reads entry `index`.
#[inline(always)]
pub fn get(data: &[Word], bits: u8, index: usize) -> u32 {
    let (word, shift) = locate(index, bits);
    ((u64::from_be_bytes(data[word]) >> shift) & mask(bits)) as u32
}

/// Whether `test` holds for an entry at one of `indices`; none after the first one is taken.
#[inline]
pub(crate) fn any(
    data: &[Word],
    bits: u8,
    mut indices: impl Iterator<Item = usize>,
    test: impl Fn(u32) -> bool,
) -> bool {
    macro_rules! fixed {
        ($b:literal) => {
            indices.any(|index| test(get(data, $b, index)))
        };
    }
    with_const_bits!(
        bits,
        fixed,
        indices.any(|index| test(get(data, bits, index)))
    )
}

/// Prefetch hint for the word of entry `index` (no read; any index is harmless).
#[inline(always)]
pub fn prefetch(data: &[Word], bits: u8, index: usize) {
    if bits == 0 || index >= MAX_ENTRIES || bits > 32 {
        return;
    }
    let (word, _) = locate(index, bits);
    soulshale_base::prefetch::read(data.as_ptr().wrapping_add(word));
}

/// Writes entry `index` and returns the previous value.
#[inline]
pub fn get_and_set(data: &mut [Word], bits: u8, index: usize, value: u32) -> u32 {
    let (word, shift) = locate(index, bits);
    let slot = &mut data[word];
    let current = u64::from_be_bytes(*slot);
    let old = (current >> shift) & mask(bits);
    let new = (current & !(mask(bits) << shift)) | ((u64::from(value) & mask(bits)) << shift);
    *slot = new.to_be_bytes();
    old as u32
}

/// Writes entry `index`.
#[inline]
pub fn set(data: &mut [Word], bits: u8, index: usize, value: u32) {
    get_and_set(data, bits, index, value);
}

/// Count palette indices, folding a uniform word into a single increment and a run of equal
/// words, as layers of terrain have them, into one word counted as often.
/// Neither padding bits nor the unused slots of the last word contribute.
pub(crate) fn histogram(data: &[Word], bits: u8, entries: usize, counts: &mut [u32; 256]) {
    macro_rules! count {
        ($b:literal) => {{
            const PER: usize = 64 / $b;
            const MASK: u64 = (1 << $b) - 1;
            const USED: u64 = u64::MAX >> (64 - PER * $b);
            let full = entries / PER;
            // Two entries of four bits are a byte: half as many increments.
            let mut pairs = [0u32; 256];
            let mut paired = false;
            let mut rest = &data[..full];
            while let Some(word) = rest.first() {
                let run = rest.iter().position(|w| w != word).unwrap_or(rest.len());
                rest = &rest[run..];
                let (value, run) = (u64::from_be_bytes(*word) & USED, run as u32);
                let first = value & MASK;
                if value == first * (USED / MASK) {
                    counts[first as usize] += PER as u32 * run;
                } else if $b == 4 {
                    paired = true;
                    for pair in word {
                        pairs[usize::from(*pair)] += run;
                    }
                } else {
                    for i in 0..PER {
                        counts[((value >> (i * $b)) & MASK) as usize] += run;
                    }
                }
            }
            if paired {
                for (pair, count) in pairs.iter().enumerate() {
                    counts[pair & 15] += count;
                    counts[pair >> 4] += count;
                }
            }
            if let Some(word) = data.get(full) {
                let value = u64::from_be_bytes(*word);
                for i in 0..entries % PER {
                    counts[((value >> (i * $b)) & MASK) as usize] += 1;
                }
            }
        }};
    }
    with_const_bits!(bits, count, unreachable!("indirect palette width"));
}

/// Finds the words with an entry of at least a limit (at most `1 << bits`, for up to 16 bits)
/// without looking at the entries one by one.
#[derive(Clone, Copy)]
pub(crate) struct AtLeast {
    bits: u8,
    /// Every second entry of a word from the lowest on, and the lowest bit of each: the entry
    /// above leaves room for the carry of a sum.
    every_second: u64,
    ones: u64,
}

impl AtLeast {
    pub(crate) fn new(bits: u8) -> Self {
        let lanes = per_word(bits).div_ceil(2);
        let ones = (0..lanes).fold(0, |ones, lane| {
            ones | 1u64 << (lane * 2 * usize::from(bits))
        });
        AtLeast {
            bits,
            every_second: ones * ((1 << bits) - 1),
            ones,
        }
    }

    /// Whether an entry of `word` is at least `limit`; padding bits may count as an entry.
    #[inline]
    pub(crate) fn any(self, word: Word, limit: usize) -> bool {
        let word = u64::from_be_bytes(word);
        // An entry of at least `limit` carries into the bit above it.
        let add = self.ones * ((1u64 << self.bits) - limit as u64);
        let low = (word & self.every_second) + add;
        let high = ((word >> self.bits) & self.every_second) + add;
        (low | high) & (self.ones << self.bits) != 0
    }
}

/// Packs `values` into fresh storage of `bits` bits.
pub fn pack(entries: usize, bits: u8, mut value_at: impl FnMut(usize) -> u32) -> Box<[Word]> {
    let mut data = zeroed(entries, bits);
    macro_rules! fixed {
        ($b:literal) => {
            pack_words::<$b>(&mut data, entries, &mut value_at)
        };
    }
    with_const_bits!(
        bits,
        fixed,
        pack_words_any(&mut data, bits, entries, &mut value_at)
    );
    data
}

/// [`pack`] for the 4096 values of rows of 16 values, four bits each from the lowest up and all
/// below `1 << bits` (at most 4 bits).
pub(crate) fn pack_rows(bits: u8, rows: &[u64; 256]) -> Box<[Word]> {
    /// `rows` with each squeezed into the lowest `16 * bits` bits, `per_word` to a word.
    fn squeezed(per_word: usize, rows: &[u64; 256], squeeze: impl Fn(u64) -> u64) -> Box<[Word]> {
        let width = 64 / per_word;
        rows.chunks_exact(per_word)
            .map(|rows| {
                let word = rows.iter().rev();
                word.fold(0u64, |word, &row| {
                    word.checked_shl(width as u32).unwrap_or(0) | squeeze(row)
                })
                .to_be_bytes()
            })
            .collect()
    }
    match bits {
        1 => squeezed(4, rows, |row| {
            let row = (row | (row >> 3)) & 0x0303_0303_0303_0303;
            let row = (row | (row >> 6)) & 0x000F_000F_000F_000F;
            let row = (row | (row >> 12)) & 0x0000_00FF_0000_00FF;
            (row | (row >> 24)) & 0xFFFF
        }),
        2 => squeezed(2, rows, |row| {
            let row = (row | (row >> 2)) & 0x0F0F_0F0F_0F0F_0F0F;
            let row = (row | (row >> 4)) & 0x00FF_00FF_00FF_00FF;
            let row = (row | (row >> 8)) & 0x0000_FFFF_0000_FFFF;
            (row | (row >> 16)) & 0xFFFF_FFFF
        }),
        4 => squeezed(1, rows, |row| row),
        _ => pack(4096, bits, |i| (rows[i >> 4] >> (4 * (i & 15))) as u32 & 15),
    }
}

#[inline(always)]
fn pack_words<const BITS: usize>(
    data: &mut [Word],
    entries: usize,
    value_at: &mut impl FnMut(usize) -> u32,
) {
    let per = 64 / BITS;
    let mask = (1u64 << BITS) - 1;
    let full = entries / per;
    for (word_index, word) in data[..full].iter_mut().enumerate() {
        let start = word_index * per;
        let mut acc = 0u64;
        for slot in 0..per {
            acc |= (u64::from(value_at(start + slot)) & mask) << (slot * BITS);
        }
        *word = acc.to_be_bytes();
    }
    if let Some(word) = data.get_mut(full) {
        let start = full * per;
        let mut acc = 0u64;
        for slot in 0..entries - start {
            acc |= (u64::from(value_at(start + slot)) & mask) << (slot * BITS);
        }
        *word = acc.to_be_bytes();
    }
}

fn pack_words_any(
    data: &mut [Word],
    bits: u8,
    entries: usize,
    value_at: &mut impl FnMut(usize) -> u32,
) {
    let per = per_word(bits);
    for (word_index, word) in data.iter_mut().enumerate() {
        let start = word_index * per;
        let end = (start + per).min(entries);
        let mut acc = 0u64;
        for (slot, index) in (start..end).enumerate() {
            acc |= (u64::from(value_at(index)) & mask(bits)) << (slot * usize::from(bits));
        }
        *word = acc.to_be_bytes();
    }
}

/// Calls `f` with every entry in index order.
#[inline]
pub fn for_each(data: &[Word], bits: u8, entries: usize, mut f: impl FnMut(usize, u32)) {
    macro_rules! fixed {
        ($b:literal) => {
            for_each_fixed::<$b>(data, entries, &mut f)
        };
    }
    with_const_bits!(bits, fixed, for_each_any(data, bits, entries, &mut f));
}

#[inline(always)]
fn for_each_fixed<const BITS: usize>(
    data: &[Word],
    entries: usize,
    f: &mut impl FnMut(usize, u32),
) {
    let per = 64 / BITS;
    let mask = (1u64 << BITS) - 1;
    let full = (entries / per).min(data.len());
    for (word_index, word) in data[..full].iter().enumerate() {
        let value = u64::from_be_bytes(*word);
        let start = word_index * per;
        for slot in 0..per {
            f(start + slot, ((value >> (slot * BITS)) & mask) as u32);
        }
    }
    let start = full * per;
    if start < entries
        && let Some(word) = data.get(full)
    {
        let value = u64::from_be_bytes(*word);
        for slot in 0..(entries - start).min(per) {
            f(start + slot, ((value >> (slot * BITS)) & mask) as u32);
        }
    }
}

fn for_each_any(data: &[Word], bits: u8, entries: usize, f: &mut impl FnMut(usize, u32)) {
    let per = per_word(bits);
    let mut index = 0;
    for word in data {
        let mut value = u64::from_be_bytes(*word);
        for _ in 0..per {
            if index == entries {
                return;
            }
            f(index, (value & mask(bits)) as u32);
            value >>= bits;
            index += 1;
        }
    }
}

/// By byte, the set of the entries of `bits` bits (1, 2 or 4) in it.
const fn held_in_bytes(bits: u32) -> [u16; 256] {
    let mut sets = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut at = 0;
        while at < 8 {
            sets[byte] |= 1 << (byte >> at & ((1 << bits) - 1));
            at += bits;
        }
        byte += 1;
    }
    sets
}

/// The storage with every entry replaced by the number `number` gives for it. `number` is asked
/// once per different entry, in the order they first occur, and its numbers fit in `bits` (at
/// most 8 bits). `different`: how many different entries there can be.
pub(crate) fn renumber(
    data: &[Word],
    bits: u8,
    entries: usize,
    different: usize,
    number: impl FnMut(u8) -> u8,
) -> Box<[Word]> {
    static ONE: [u16; 256] = held_in_bytes(1);
    static TWO: [u16; 256] = held_in_bytes(2);
    static FOUR: [u16; 256] = held_in_bytes(4);
    match bits {
        1 => renumber_bytes::<1>(data, &ONE, different, number),
        2 => renumber_bytes::<2>(data, &TWO, different, number),
        4 => renumber_bytes::<4>(data, &FOUR, different, number),
        3 => renumber_words::<3>(data, entries, number),
        5 => renumber_words::<5>(data, entries, number),
        6 => renumber_words::<6>(data, entries, number),
        7 => renumber_words::<7>(data, entries, number),
        8 => renumber_words::<8>(data, entries, number),
        _ => unreachable!("indirect palette width"),
    }
}

/// [`renumber`] of entries that fill whole bytes: a byte is looked up at once.
fn renumber_bytes<const BITS: usize>(
    data: &[Word],
    held: &[u16; 256],
    different: usize,
    mut number: impl FnMut(u8) -> u8,
) -> Box<[Word]> {
    let mut seen = 0u16;
    let mut numbers = [0u8; 16];
    for word in data {
        let here = word
            .iter()
            .fold(0, |set, &byte| set | held[usize::from(byte)]);
        if here & !seen == 0 {
            continue;
        }
        let mut word = u64::from_be_bytes(*word);
        for _ in 0..64 / BITS {
            let entry = word as usize & ((1 << BITS) - 1);
            if seen >> entry & 1 == 0 {
                seen |= 1 << entry;
                numbers[entry] = number(entry as u8);
            }
            word >>= BITS;
        }
        if seen.count_ones() as usize == different {
            break;
        }
    }
    let bytes: [u8; 256] = std::array::from_fn(|byte| {
        (0..8).step_by(BITS).fold(0, |new, at| {
            new | numbers[byte >> at & ((1 << BITS) - 1)] << at
        })
    });
    data.iter()
        .map(|word| word.map(|byte| bytes[usize::from(byte)]))
        .collect()
}

/// [`renumber`] entry by entry.
fn renumber_words<const BITS: usize>(
    data: &[Word],
    entries: usize,
    mut number: impl FnMut(u8) -> u8,
) -> Box<[Word]> {
    let per = 64 / BITS;
    let mut numbers = [None; 256];
    let mut new = |word: Word, used: usize| {
        let old = u64::from_be_bytes(word);
        let mut new = 0;
        for slot in 0..used {
            let entry = (old >> (slot * BITS)) as usize & ((1 << BITS) - 1);
            let number = *numbers[entry].get_or_insert_with(|| number(entry as u8));
            new |= u64::from(number) << (slot * BITS);
        }
        new.to_be_bytes()
    };
    let (full, last) = data.split_at(entries / per);
    let mut out = Vec::with_capacity(data.len());
    let mut before = None;
    for &word in full {
        // Most words repeat the one before.
        let word = match before {
            Some((old, new)) if old == word => new,
            _ => {
                let new = new(word, per);
                before = Some((word, new));
                new
            }
        };
        out.push(word);
    }
    out.extend(last.iter().map(|&word| new(word, entries % per)));
    out.into_boxed_slice()
}

/// Writes every entry, mapped by `map`, into `out` (one per entry, in index order): the
/// unchecked bulk form of [`for_each`].
#[inline]
pub fn unpack(data: &[Word], bits: u8, out: &mut [u16], map: impl Fn(u32) -> u16) {
    macro_rules! fixed {
        ($b:literal) => {
            unpack_fixed::<$b>(data, out, &map)
        };
    }
    with_const_bits!(
        bits,
        fixed,
        for_each_any(data, bits, out.len(), &mut |i, v| out[i] = map(v))
    );
}

#[inline(always)]
fn unpack_fixed<const BITS: usize>(data: &[Word], out: &mut [u16], map: &impl Fn(u32) -> u16) {
    let per = 64 / BITS;
    let mask = (1u64 << BITS) - 1;
    let mut chunks = out.chunks_exact_mut(per);
    let mut words = data.iter();
    for (chunk, word) in (&mut chunks).zip(&mut words) {
        let value = u64::from_be_bytes(*word);
        for (slot, out) in chunk.iter_mut().enumerate() {
            *out = map(((value >> (slot * BITS)) & mask) as u32);
        }
    }
    let rest = chunks.into_remainder();
    if let Some(word) = words.next() {
        let value = u64::from_be_bytes(*word);
        for (slot, out) in rest.iter_mut().enumerate() {
            *out = map(((value >> (slot * BITS)) & mask) as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_division_is_exact() {
        for bits in 1..=16u8 {
            let per = per_word(bits);
            for index in 0..MAX_ENTRIES {
                let (word, shift) = locate(index, bits);
                assert_eq!(word, index / per, "bits {bits} index {index}");
                assert_eq!(shift as usize, (index % per) * usize::from(bits));
            }
        }
    }

    /// Counting entries by pairs and runs of words and looking for high ones by whole words say
    /// the same as reading each entry.
    #[test]
    fn whole_words_tell_what_the_entries_do() {
        for entries in [4096, 64] {
            for bits in 1..=8u8 {
                // Runs of equal words, uniform words, single entries of each value.
                let value = |i: usize| match i / 640 {
                    0 => (i / 32 % 2) as u32,
                    1 => 0,
                    _ => ((i * i / 7 + i / 5) % (1 << bits)) as u32,
                };
                let data = pack(entries, bits, value);
                let mut expected = [0; 256];
                for i in 0..entries {
                    expected[value(i) as usize] += 1;
                }
                let mut counts = [0; 256];
                histogram(&data, bits, entries, &mut counts);
                assert_eq!(counts, expected, "bits {bits}");
                let at_least = AtLeast::new(bits);
                for (word, packed) in data.iter().enumerate() {
                    let start = word * per_word(bits);
                    let highest = (start..entries.min(start + per_word(bits)))
                        .map(value)
                        .max();
                    let highest = highest.unwrap() as usize;
                    for limit in 1..=1 << bits {
                        assert_eq!(at_least.any(*packed, limit), highest >= limit);
                    }
                }
            }
        }
    }

    #[test]
    fn layout_matches_simple_bit_storage() {
        // Three 5-bit values: 12 per word, value 0 in the lowest bits of word 0.
        let mut data = zeroed(4096, 5);
        set(&mut data, 5, 0, 0b10101);
        set(&mut data, 5, 1, 0b00011);
        set(&mut data, 5, 12, 0b11111);
        assert_eq!(u64::from_be_bytes(data[0]), 0b00011_10101);
        assert_eq!(u64::from_be_bytes(data[1]), 0b11111);
        assert_eq!(data.len(), 342);
        let packed = pack(4096, 5, |i| get(&data, 5, i));
        assert_eq!(packed, data);
        let mut seen = 0;
        for_each(&data, 5, 4096, |i, v| {
            assert_eq!(v, get(&data, 5, i));
            seen += 1;
        });
        assert_eq!(seen, 4096);
    }

    #[test]
    fn constant_widths_match_generic_loops() {
        for entries in [4096, 64, 27] {
            for bits in 1..=16u8 {
                let value = |i: usize| ((i * 7919 + 13) % (1 << bits)) as u32;
                let packed = pack(entries, bits, value);
                let mut generic = zeroed(entries, bits);
                pack_words_any(&mut generic, bits, entries, &mut |i| value(i));
                assert_eq!(packed, generic, "bits {bits} entries {entries}");
                let mut seen = Vec::new();
                for_each(&packed, bits, entries, |i, v| seen.push((i, v)));
                let mut expected = Vec::new();
                for_each_any(&packed, bits, entries, &mut |i, v| expected.push((i, v)));
                assert_eq!(seen, expected);
                assert_eq!(seen.len(), entries);
                let mut out = vec![0u16; entries];
                unpack(&packed, bits, &mut out, |v| v as u16);
                assert!(
                    out.iter()
                        .enumerate()
                        .all(|(i, &v)| u32::from(v) == value(i))
                );
            }
        }
    }
}

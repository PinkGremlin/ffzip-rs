pub(crate) mod bits;
mod fast_lengths;
pub(crate) mod format;
mod huffman;

pub(crate) use huffman::{StoredRange, encode_blocks, encode_mixed, stored_blocks};
use bits::Bits;

const END: usize = 256;
const MAX_MATCH: usize = 258;
const MAX_MATCH_CODE: usize = 285;
const LIT_CODES: usize = 286;
const BASE: [usize; 28] = [
	3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67,
	83, 99, 115, 131, 163, 195, 227,
];
const ORDER: [usize; 18] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1];
const CL_WIDTH: [u8; 5] = [3, 3, 3, 4, 4];
const CL_BITS: [u16; 5] = [1, 5, 3, 7, 15];

pub(crate) fn encode_periodic(input: &[u8], period: usize, last: bool) -> Vec<u8> {
	let seed = &input[..period];
	let remaining = input.len() - period;
	let tail = remaining % MAX_MATCH;
	let tail_code = (tail >= 3).then(|| BASE.partition_point(|&n| n <= tail) - 1);
	let lengths = trees(seed, tail_code);
	let codes = reversed_codes(&lengths[..LIT_CODES]);
	let mut bits = Bits::new(32 + remaining / (MAX_MATCH * 4));

	bits.put(u16::from(last), 1);
	bits.put(2, 2);
	bits.put((LIT_CODES - 257) as u16, 5);
	bits.put((period - 1) as u16, 5);
	bits.put((ORDER.len() - 4) as u16, 4);
	for symbol in ORDER {
		let width = if symbol == 18 { 1 } else { CL_WIDTH.get(symbol).copied().unwrap_or(0) };
		bits.put(u16::from(width), 3);
	}
	write_lengths(&mut bits, &lengths[..LIT_CODES + period]);

	for &byte in seed {
		let symbol = byte as usize;
		bits.put(codes[symbol], lengths[symbol]);
	}
	// The full-length match and the only distance both have a one-bit zero code.
	bits.zeros((remaining / MAX_MATCH) * 2);
	if let Some(code) = tail_code {
		let symbol = 257 + code;
		bits.put(codes[symbol], lengths[symbol]);
		bits.put((tail - BASE[code]) as u16, (code / 4).saturating_sub(1) as u8);
		bits.put(0, 1);
	} else {
		for &byte in &input[input.len() - tail..] {
			let symbol = byte as usize;
			bits.put(codes[symbol], lengths[symbol]);
		}
	}
	bits.put(codes[END], lengths[END]);

	if last {
		return bits.finish();
	}
	// A sync-flush boundary lets the next chunk start on its own byte.
	bits.put(0, 3);
	let mut out = bits.finish();
	out.extend_from_slice(&[0, 0, 0xff, 0xff]);
	out
}

fn trees(seed: &[u8], tail_code: Option<usize>) -> [u8; LIT_CODES + 4] {
	let mut lengths = [0; LIT_CODES + 4];
	for &byte in seed {
		lengths[byte as usize] = 1;
	}
	lengths[END] = 1;
	if let Some(code) = tail_code {
		lengths[257 + code] = 1;
	}

	// Reserve half the tree for the common match and balance the other half.
	let count = lengths[..MAX_MATCH_CODE].iter().filter(|&&n| n != 0).count();
	let depth = count.ilog2() as u8 + 1;
	let mut short = (1 << depth) - count;
	for len in lengths[..MAX_MATCH_CODE].iter_mut().filter(|n| **n != 0) {
		*len = depth + u8::from(short == 0);
		short = short.saturating_sub(1);
	}
	lengths[MAX_MATCH_CODE] = 1;
	lengths[LIT_CODES + seed.len() - 1] = 1;
	lengths
}

fn reversed_codes(lengths: &[u8]) -> [u16; LIT_CODES] {
	let mut count = [0u16; 5];
	for &len in lengths.iter().filter(|&&n| n != 0) {
		count[len as usize] += 1;
	}
	let mut next = [0u16; 5];
	for len in 1..next.len() {
		next[len] = (next[len - 1] + count[len - 1]) << 1;
	}
	let mut codes = [0; LIT_CODES];
	for (symbol, &len) in lengths.iter().enumerate().filter(|&(_, &n)| n != 0) {
		let code = &mut next[len as usize];
		codes[symbol] = code.reverse_bits() >> (16 - len);
		*code += 1;
	}
	codes
}

fn write_lengths(bits: &mut Bits, lengths: &[u8]) {
	let mut i = 0;
	while i < lengths.len() {
		let width = lengths[i] as usize;
		if width != 0 {
			bits.put(CL_BITS[width], CL_WIDTH[width]);
			i += 1;
			continue;
		}

		let end = lengths[i..].iter().position(|&n| n != 0)
			.map_or(lengths.len(), |skip| i + skip);
		while end - i >= 11 {
			let n = (end - i).min(138);
			bits.put(0, 1);
			bits.put((n - 11) as u16, 7);
			i += n;
		}
		while i < end {
			bits.put(CL_BITS[0], CL_WIDTH[0]);
			i += 1;
		}
	}
}

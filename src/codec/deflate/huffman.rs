use super::bits::Bits;
use super::fast_lengths;
use super::format::{BASE, DIST_CODES, END, LEN_INDEX, LIT_CODES, ORDER, dist_info};

fn canonical(lens: &[u8], max_bits: usize) -> Vec<u16> {
	let mut count = [0u32; 16];
	for &len in lens {
		if len != 0 {
			count[len as usize] += 1;
		}
	}
	let mut next = [0u32; 16];
	for bits in 1..=max_bits {
		next[bits] = (next[bits - 1] + count[bits - 1]) << 1;
	}
	let mut codes = vec![0u16; lens.len()];
	for (symbol, &len) in lens.iter().enumerate() {
		if len != 0 {
			let code = &mut next[len as usize];
			codes[symbol] = (*code as u16).reverse_bits() >> (16 - len);
			*code += 1;
		}
	}
	codes
}

#[derive(Clone, Copy)]
struct Rle {
	symbol: u8,
	extra: u16,
	bits: u8,
}

fn rle_lengths(lengths: &[u8]) -> Vec<Rle> {
	let mut out = Vec::new();
	let mut i = 0;
	while i < lengths.len() {
		let value = lengths[i];
		let end = lengths[i..]
			.iter()
			.position(|&n| n != value)
			.map_or(lengths.len(), |skip| i + skip);
		let mut run = end - i;
		if value == 0 {
			while run >= 11 {
				let count = run.min(138);
				out.push(Rle { symbol: 18, extra: (count - 11) as u16, bits: 7 });
				run -= count;
			}
			if run >= 3 {
				out.push(Rle { symbol: 17, extra: (run - 3) as u16, bits: 3 });
				run = 0;
			}
			for _ in 0..run {
				out.push(Rle { symbol: 0, extra: 0, bits: 0 });
			}
		} else {
			out.push(Rle { symbol: value, extra: 0, bits: 0 });
			run -= 1;
			while run > 6 {
				let count = if run - 6 < 3 { run - 3 } else { 6 };
				out.push(Rle { symbol: 16, extra: (count - 3) as u16, bits: 2 });
				run -= count;
			}
			if run >= 3 {
				out.push(Rle { symbol: 16, extra: (run - 3) as u16, bits: 2 });
				run = 0;
			}
			for _ in 0..run {
				out.push(Rle { symbol: value, extra: 0, bits: 0 });
			}
		}
		i = end;
	}
	out
}


pub(crate) fn stored_blocks(input: &[u8], last: bool) -> Vec<u8> {
	let mut out = Vec::with_capacity(input.len() + (input.len() / 65535 + 1) * 5);
	let mut pos = 0;
	loop {
		let n = (input.len() - pos).min(65535);
		let final_block = last && pos + n == input.len();
		out.push(u8::from(final_block));
		out.extend_from_slice(&(n as u16).to_le_bytes());
		out.extend_from_slice(&(!(n as u16)).to_le_bytes());
		out.extend_from_slice(&input[pos..pos + n]);
		pos += n;
		if pos == input.len() {
			break;
		}
	}
	out
}

pub(crate) fn emit_block(tokens: &[u32], final_block: bool, bits: &mut Bits) {
	let mut lit_freq = [0u32; LIT_CODES];
	let mut dist_freq = [0u32; DIST_CODES];
	for &token in tokens {
		if token & 0x8000_0000 == 0 {
			lit_freq[token as usize] += 1;
		} else {
			let len = ((token >> 16) & 0x1ff) as usize;
			let dist = (token & 0xffff) as u16;
			let li = LEN_INDEX[len] as usize;
			lit_freq[257 + li] += 1;
			let (code, _, _) = dist_info(dist);
			dist_freq[code as usize] += 1;
		}
	}
	lit_freq[END] = 1;
	if dist_freq.iter().filter(|&&f| f != 0).count() < 2 {
		let dummy = if dist_freq[0] == 0 { 0 } else { 1 };
		dist_freq[dummy] = 1;
	}
	let lit_lengths = fast_lengths::lengths::<35>(&lit_freq, 15);
	let dist_lengths = fast_lengths::lengths::<35>(&dist_freq, 15);
	let nlit = lit_lengths.iter().rposition(|&len| len != 0).unwrap() + 1;
	let ndist = dist_lengths.iter().rposition(|&len| len != 0).unwrap() + 1;
	let mut combined = Vec::with_capacity(nlit + ndist);
	combined.extend_from_slice(&lit_lengths[..nlit]);
	combined.extend_from_slice(&dist_lengths[..ndist]);
	let rle = rle_lengths(&combined);
	let mut cl_freq = [0u32; 19];
	for token in &rle {
		cl_freq[token.symbol as usize] += 1;
	}
	if cl_freq.iter().filter(|&&f| f != 0).count() < 2 {
		let dummy = if cl_freq[0] == 0 { 0 } else { 1 };
		cl_freq[dummy] = 1;
	}
	let cl_lengths = fast_lengths::lengths::<35>(&cl_freq, 7);
	let hclen = ORDER
		.iter()
		.rposition(|&s| cl_lengths[s] != 0)
		.unwrap_or(0)
		.max(3)
		+ 1;
	let lit_codes = canonical(&lit_lengths, 15);
	let dist_codes = canonical(&dist_lengths, 15);
	let cl_codes = canonical(&cl_lengths, 7);

	bits.put(final_block as u16, 1);
	bits.put(2, 2);
	bits.put((nlit - 257) as u16, 5);
	bits.put((ndist - 1) as u16, 5);
	bits.put((hclen - 4) as u16, 4);
	for &symbol in &ORDER[..hclen] {
		bits.put(cl_lengths[symbol] as u16, 3);
	}
	for token in &rle {
		bits.put(cl_codes[token.symbol as usize], cl_lengths[token.symbol as usize]);
		if token.bits != 0 {
			bits.put(token.extra, token.bits);
		}
	}
	for &token in tokens {
		if token & 0x8000_0000 == 0 {
			let b = token as usize;
			bits.put(lit_codes[b], lit_lengths[b]);
		} else {
			let len = ((token >> 16) & 0x1ff) as usize;
			let dist = (token & 0xffff) as u16;
			let li = LEN_INDEX[len] as usize;
			let lc = 257 + li;
			bits.put(lit_codes[lc], lit_lengths[lc]);
			if (8..28).contains(&li) {
				let extra_bits = ((li - 4) / 4) as u8;
				let extra = (len - BASE[li]) as u16;
				bits.put(extra, extra_bits);
			}
			let (dc, de, db) = dist_info(dist);
			bits.put(dist_codes[dc as usize], dist_lengths[dc as usize]);
			if db != 0 {
				bits.put(de, db);
			}
		}
	}
	bits.put(lit_codes[END], lit_lengths[END]);
}

use super::bits::Bits;
use super::fast_lengths;
use super::format::{BASE, DIST_CODES, END, LEN_INDEX, LIT_CODES, MAX_MATCH, ORDER, dist_info};

const STORED_LIMIT: usize = 65535;
const FIXED_RUN_TOKENS: usize = 8;
const LEAF_TOKENS: usize = 32 * 1024;

fn canonical(lens: &[u8], max_bits: usize, codes: &mut [u16]) {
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
	for (symbol, &len) in lens.iter().enumerate() {
		if len != 0 {
			let code = &mut next[len as usize];
			codes[symbol] = (*code as u16).reverse_bits() >> (16 - len);
			*code += 1;
		}
	}
}

#[derive(Clone, Copy)]
struct Rle {
	symbol: u8,
	extra: u16,
	bits: u8,
}

fn rle_lengths(lengths: &[u8], out: &mut [Rle]) -> usize {
	let mut n = 0usize;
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
				out[n] = Rle { symbol: 18, extra: (count - 11) as u16, bits: 7 };
				n += 1;
				run -= count;
			}
			if run >= 3 {
				out[n] = Rle { symbol: 17, extra: (run - 3) as u16, bits: 3 };
				n += 1;
				run = 0;
			}
			for _ in 0..run {
				out[n] = Rle { symbol: 0, extra: 0, bits: 0 };
				n += 1;
			}
		} else {
			out[n] = Rle { symbol: value, extra: 0, bits: 0 };
			n += 1;
			run -= 1;
			while run > 6 {
				let count = if run - 6 < 3 { run - 3 } else { 6 };
				out[n] = Rle { symbol: 16, extra: (count - 3) as u16, bits: 2 };
				n += 1;
				run -= count;
			}
			if run >= 3 {
				out[n] = Rle { symbol: 16, extra: (run - 3) as u16, bits: 2 };
				n += 1;
				run = 0;
			}
			for _ in 0..run {
				out[n] = Rle { symbol: value, extra: 0, bits: 0 };
				n += 1;
			}
		}
		i = end;
	}
	n
}


pub(crate) fn stored_blocks(input: &[u8], last: bool) -> Vec<u8> {
	let mut out = Vec::with_capacity(stored_size(input.len()));
	let mut pos = 0;
	loop {
		let n = (input.len() - pos).min(STORED_LIMIT);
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

fn stored_size(len: usize) -> usize {
	len + len.max(1).div_ceil(STORED_LIMIT) * 5
}

struct Frequencies {
	lit: [u32; LIT_CODES],
	dist: [u32; DIST_CODES],
}

impl Frequencies {
	fn count(tokens: &[u32]) -> Self {
		let mut f = Self { lit: [0; LIT_CODES], dist: [0; DIST_CODES] };
		for &token in tokens {
			if token & 0x8000_0000 == 0 {
				f.lit[token as usize] += 1;
			} else {
				let len = ((token >> 16) & 0x1ff) as usize;
				let dist = (token & 0xffff) as u16;
				f.lit[257 + LEN_INDEX[len] as usize] += 1;
				f.dist[dist_info(dist).0 as usize] += 1;
			}
		}
		f
	}

	fn merge(&mut self, other: &Self) {
		for (a, b) in self.lit.iter_mut().zip(other.lit.iter()) {
			*a += b;
		}
		for (a, b) in self.dist.iter_mut().zip(other.dist.iter()) {
			*a += b;
		}
	}

	fn extra_bits(&self) -> usize {
		let len = (8..28).map(|i| self.lit[257 + i] as usize * ((i - 4) / 4)).sum::<usize>();
		let dist = (4..DIST_CODES).map(|i| self.dist[i] as usize * (i / 2 - 1)).sum::<usize>();
		len + dist
	}
}

struct Tree {
	lit: [u8; LIT_CODES],
	dist: [u8; DIST_CODES],
	cl: [u8; 19],
	rle: [Rle; LIT_CODES + DIST_CODES],
	rle_n: usize,
	nlit: usize,
	ndist: usize,
	hclen: usize,
}

fn build_tree(f: &Frequencies) -> Tree {
	let mut lit_freq = f.lit;
	let mut dist_freq = f.dist;
	lit_freq[END] = 1;
	if dist_freq.iter().filter(|&&f| f != 0).count() < 2 {
		let dummy = if dist_freq[0] == 0 { 0 } else { 1 };
		dist_freq[dummy] = 1;
	}
	let mut lit_lengths = [0u8; LIT_CODES];
	let mut dist_lengths = [0u8; DIST_CODES];
	lengths(&lit_freq, 15, &mut lit_lengths);
	lengths(&dist_freq, 15, &mut dist_lengths);
	let nlit = lit_lengths.iter().rposition(|&len| len != 0).unwrap() + 1;
	let ndist = dist_lengths.iter().rposition(|&len| len != 0).unwrap() + 1;
	let mut combined = [0u8; LIT_CODES + DIST_CODES];
	combined[..nlit].copy_from_slice(&lit_lengths[..nlit]);
	combined[nlit..nlit + ndist].copy_from_slice(&dist_lengths[..ndist]);
	let mut rle_buf = [Rle { symbol: 0, extra: 0, bits: 0 }; LIT_CODES + DIST_CODES];
	let rle_n = rle_lengths(&combined[..nlit + ndist], &mut rle_buf);
	let rle = &rle_buf[..rle_n];
	let mut cl_freq = [0u32; 19];
	for token in rle {
		cl_freq[token.symbol as usize] += 1;
	}
	if cl_freq.iter().filter(|&&f| f != 0).count() < 2 {
		let dummy = if cl_freq[0] == 0 { 0 } else { 1 };
		cl_freq[dummy] = 1;
	}
	let mut cl_lengths = [0u8; 19];
	lengths(&cl_freq, 7, &mut cl_lengths);
	let hclen = ORDER
		.iter()
		.rposition(|&s| cl_lengths[s] != 0)
		.unwrap_or(0)
		.max(3)
		+ 1;
	Tree {
		lit: lit_lengths, dist: dist_lengths, cl: cl_lengths,
		rle: rle_buf, rle_n, nlit, ndist, hclen,
	}
}

impl Tree {
	fn code_bits(&self, f: &Frequencies) -> usize {
		let lit = weighted_bits(&self.lit, &f.lit);
		let dist = weighted_bits(&self.dist, &f.dist);
		let rle = self.rle[..self.rle_n].iter()
			.map(|t| self.cl[t.symbol as usize] as usize + t.bits as usize)
			.sum::<usize>();
		17 + 3 * self.hclen + rle + self.lit[END] as usize + lit + dist
	}
}

fn weighted_bits<const N: usize>(widths: &[u8; N], freq: &[u32; N]) -> usize {
	widths.iter().zip(freq).map(|(&width, &n)| width as usize * n as usize).sum()
}

const fn fixed_codes() -> ([u8; LIT_CODES], [u16; LIT_CODES], [u16; DIST_CODES]) {
	let mut widths = [0; LIT_CODES];
	let mut lit = [0; LIT_CODES];
	let mut dist = [0; DIST_CODES];
	let mut i = 0;
	while i < LIT_CODES {
		let (code, width) = match i {
			0..=143 => (i + 48, 8),
			144..=255 => (i + 256, 9),
			256..=279 => (i - 256, 7),
			_ => (i - 88, 8),
		};
		widths[i] = width;
		lit[i] = (code as u16).reverse_bits() >> (16 - width);
		i += 1;
	}
	i = 0;
	while i < DIST_CODES {
		dist[i] = (i as u16).reverse_bits() >> 11;
		i += 1;
	}
	(widths, lit, dist)
}

const FIXED: ([u8; LIT_CODES], [u16; LIT_CODES], [u16; DIST_CODES]) = fixed_codes();

fn emit_tree(tree: &Tree, tokens: &[u32], last: bool, bits: &mut Bits) {
	let Tree { lit, dist, cl, nlit, ndist, hclen, .. } = tree;
	let mut lit_codes = [0; LIT_CODES];
	let mut dist_codes = [0; DIST_CODES];
	let mut cl_codes = [0u16; 19];
	canonical(lit, 15, &mut lit_codes);
	canonical(dist, 15, &mut dist_codes);
	canonical(cl, 7, &mut cl_codes);

	bits.put(4 | u16::from(last), 3);
	bits.put((nlit - 257) as u16, 5);
	bits.put((ndist - 1) as u16, 5);
	bits.put((hclen - 4) as u16, 4);
	for &symbol in &ORDER[..*hclen] {
		bits.put(cl[symbol] as u16, 3);
	}
	for token in &tree.rle[..tree.rle_n] {
		bits.put(cl_codes[token.symbol as usize], cl[token.symbol as usize]);
		if token.bits != 0 {
			bits.put(token.extra, token.bits);
		}
	}
	write_tokens(tokens, bits, lit, &lit_codes, dist, &dist_codes);
}

fn write_tokens(
	tokens: &[u32], bits: &mut Bits,
	lit_widths: &[u8; LIT_CODES], lit_codes: &[u16; LIT_CODES],
	dist_widths: &[u8; DIST_CODES], dist_codes: &[u16; DIST_CODES],
) {
	if tokens.len() <= 64 {
		write_tokens_small(tokens, bits, lit_widths, lit_codes, dist_widths, dist_codes);
		return;
	}
	let mut lengths = [(0u32, 0u8); MAX_MATCH + 1];
	for len in 3..=MAX_MATCH {
		let li = LEN_INDEX[len] as usize;
		let sym = 257 + li;
		let extra_bits = if (8..28).contains(&li) { ((li - 4) / 4) as u8 } else { 0 };
		let width = lit_widths[sym];
		lengths[len] = (
			u32::from(lit_codes[sym]) | (((len - BASE[li]) as u32) << width),
			width + extra_bits,
		);
	}
	bits.write_words(|words| {
		for &token in tokens {
			let (code, width) = if token & 0x8000_0000 == 0 {
				(u64::from(lit_codes[token as usize]), lit_widths[token as usize])
			} else {
				let (len_code, len_width) = lengths[((token >> 16) & 0x1ff) as usize];
				let (dc, de, db) = dist_info((token & 0xffff) as u16);
				let dw = dist_widths[dc as usize];
				let dc = u32::from(dist_codes[dc as usize]) | (u32::from(de) << dw);
				(u64::from(len_code) | (u64::from(dc) << len_width), len_width + dw + db)
			};
			words.put(code, width);
		}
		words.put(u64::from(lit_codes[END]), lit_widths[END]);
	});
}

struct Block {
	end: usize,
	tree: Option<Tree>,
}

// Count each token once at the leaves. At each node compare the exact cost of
// keeping its best children against replacing them with a single block.
fn plan(tokens: &[u32], end: usize, blocks: &mut Vec<Block>) -> (Frequencies, usize) {
	let start = blocks.len();
	let (f, split_bits) = if tokens.len() > LEAF_TOKENS {
		let mid = tokens.len() / 2;
		let (mut left, a) = plan(&tokens[..mid], end - (tokens.len() - mid), blocks);
		let (right, b) = plan(&tokens[mid..], end, blocks);
		left.merge(&right);
		(left, a + b)
	} else {
		(Frequencies::count(tokens), usize::MAX)
	};
	let tree = build_tree(&f);
	let dynamic = tree.code_bits(&f);
	let fixed = 3 + FIXED.0[END] as usize + weighted_bits(&FIXED.0, &f.lit)
		+ 5 * f.dist.iter().sum::<u32>() as usize;
	let whole = dynamic.min(fixed) + f.extra_bits();
	if whole <= split_bits {
		blocks.truncate(start);
		blocks.push(Block { end, tree: (dynamic <= fixed).then_some(tree) });
	}
	(f, whole.min(split_bits))
}

pub(crate) fn encode_blocks(input: &[u8], tokens: &[u32], last: bool) -> Vec<u8> {
	let mut blocks = Vec::new();
	let (_, cost) = plan(tokens, tokens.len(), &mut blocks);
	// All coded alternatives have identical framing; stored blocks end aligned already.
	let bytes = if last { cost.div_ceil(8) } else { (cost + 3).div_ceil(8) + 4 };
	if stored_size(input.len()) < bytes {
		return stored_blocks(input, last);
	}
	let mut bits = Bits::new(bytes);
	let mut start = 0;
	for block in &blocks {
		let final_block = last && block.end == tokens.len();
		let data = &tokens[start..block.end];
		if let Some(tree) = &block.tree {
			emit_tree(tree, data, final_block, &mut bits);
		} else {
			bits.put(2 | u16::from(final_block), 3);
			write_tokens(data, &mut bits, &FIXED.0, &FIXED.1, &[5; DIST_CODES], &FIXED.2);
		}
		start = block.end;
	}
	if !last {
		// Empty stored block marks the sync-flush boundary between chunks.
		bits.put(0, 3);
	}
	let mut out = bits.finish();
	if !last {
		out.extend_from_slice(&[0, 0, 0xff, 0xff]);
	}
	debug_assert_eq!(out.len(), bytes);
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use flate2::read::DeflateDecoder;
	use std::io::Read;

	#[test]
	fn splits_when_the_literal_distribution_changes() {
		let mut tokens = vec![0; LEAF_TOKENS];
		tokens.resize(2 * LEAF_TOKENS, 255);
		let input: Vec<_> = tokens.iter().map(|&t| t as u8).collect();
		let mut single = Bits::new(0);
		emit_tree(&build_tree(&Frequencies::count(&tokens)), &tokens, true, &mut single);
		let encoded = encode_blocks(&input, &tokens, true);
		assert!(encoded.len() < single.finish().len());
		let mut decoded = Vec::new();
		DeflateDecoder::new(&encoded[..]).read_to_end(&mut decoded).unwrap();
		assert_eq!(decoded, input);
	}
}

pub(crate) struct StoredRange {
	pub(crate) token_start: usize,
	pub(crate) token_end: usize,
	pub(crate) start: usize,
	pub(crate) end: usize,
}

enum Segment {
	Coded { start: usize, end: usize },
	Raw { start: usize, end: usize },
}

enum OutBlock<'a> {
	Coded { data: &'a [u32], tree: Option<Tree> },
	Stored { data: &'a [u8] },
}

fn write_block(data: &[u32], tree: Option<&Tree>, final_block: bool, bits: &mut Bits) {
	if let Some(tree) = tree {
		emit_tree(tree, data, final_block, bits);
	} else {
		bits.put(2 | u16::from(final_block), 3);
		write_tokens(data, bits, &FIXED.0, &FIXED.1, &[5; DIST_CODES], &FIXED.2);
	}
}

fn write_stored(data: &[u8], final_block: bool, bits: &mut Bits) {
	debug_assert!(!data.is_empty() && data.len() <= STORED_LIMIT);
	bits.put(u16::from(final_block), 3);
	bits.align();
	let len = data.len() as u16;
	let mut header = [0u8; 4];
	header[..2].copy_from_slice(&len.to_le_bytes());
	header[2..].copy_from_slice(&(!len).to_le_bytes());
	bits.put_raw(&header);
	bits.put_raw(data);
}

fn finish_stream(mut bits: Bits, last: bool) -> Vec<u8> {
	if !last {
		bits.put(0, 3);
	}
	let mut out = bits.finish();
	if !last {
		out.extend_from_slice(&[0, 0, 0xff, 0xff]);
	}
	out
}

fn split_segments(tokens_len: usize, input_len: usize, ranges: &[StoredRange]) -> Vec<Segment> {
	let mut out = Vec::new();
	let mut coded_start = 0usize;
	for range in ranges {
		debug_assert!(range.token_start >= coded_start && range.token_end <= tokens_len);
		if range.token_start > coded_start {
			out.push(Segment::Coded { start: coded_start, end: range.token_start });
		}
		if let Some(Segment::Raw { end, .. }) = out.last_mut() {
			*end = range.end;
		} else {
			out.push(Segment::Raw { start: range.start, end: range.end });
		}
		coded_start = range.token_end;
	}
	if coded_start < tokens_len {
		out.push(Segment::Coded { start: coded_start, end: tokens_len });
	}
	debug_assert!(ranges.last().map_or(true, |range| range.end <= input_len));
	out
}

pub(crate) fn encode_mixed(
	input: &[u8],
	tokens: &[u32],
	ranges: &[StoredRange],
	last: bool,
) -> Vec<u8> {
	let mut base_blocks = Vec::new();
	let (_, base_cost) = plan(tokens, tokens.len(), &mut base_blocks);
	let base_bytes = if last { base_cost.div_ceil(8) } else { (base_cost + 3).div_ceil(8) + 4 };

	let segments = split_segments(tokens.len(), input.len(), ranges);
	let mut mixed_blocks: Vec<OutBlock<'_>> = Vec::new();
	let mut mixed_bits = 0usize;
	for segment in &segments {
		match *segment {
			Segment::Coded { start, end } => {
				let run = &tokens[start..end];
				if run.len() <= FIXED_RUN_TOKENS {
					mixed_bits += fixed_cost(run);
					mixed_blocks.push(OutBlock::Coded { data: run, tree: None });
					continue;
				}
				if run.len() <= LEAF_TOKENS {
					let (tree, cost) = plan_leaf(run);
					mixed_bits += cost;
					mixed_blocks.push(OutBlock::Coded { data: run, tree });
					continue;
				}
				let mut blocks = Vec::new();
				let (_, cost) = plan(run, run.len(), &mut blocks);
				mixed_bits += cost;
				let mut block_start = 0usize;
				for block in blocks {
					mixed_blocks.push(OutBlock::Coded {
						data: &run[block_start..block.end],
						tree: block.tree,
					});
					block_start = block.end;
				}
			}
			Segment::Raw { start, end } => {
				let mut pos = start;
				while pos < end {
					let n = (end - pos).min(STORED_LIMIT);
					let offset = mixed_bits & 7;
					let pad = (8 - ((offset + 3) & 7)) & 7;
					mixed_bits += 3 + pad + 32 + 8 * n;
					mixed_blocks.push(OutBlock::Stored { data: &input[pos..pos + n] });
					pos += n;
				}
			}
		}
	}
	let mixed_bytes = if last { mixed_bits.div_ceil(8) } else { (mixed_bits + 3).div_ceil(8) + 4 };
	let whole_bytes = stored_size(input.len());
	if whole_bytes < base_bytes.min(mixed_bytes) {
		return stored_blocks(input, last);
	}
	if base_bytes <= mixed_bytes {
		let mut bits = Bits::new(base_bytes);
		let mut start = 0usize;
		for (i, block) in base_blocks.iter().enumerate() {
			let final_block = last && i + 1 == base_blocks.len();
			write_block(&tokens[start..block.end], block.tree.as_ref(), final_block, &mut bits);
			start = block.end;
		}
		let out = finish_stream(bits, last);
		debug_assert_eq!(out.len(), base_bytes);
		return out;
	}
	let mut bits = Bits::new(mixed_bytes);
	let total = mixed_blocks.len();
	for (i, block) in mixed_blocks.iter().enumerate() {
		let final_block = last && i + 1 == total;
		match block {
			OutBlock::Coded { data, tree } => {
				write_block(data, tree.as_ref(), final_block, &mut bits);
			}
			OutBlock::Stored { data } => write_stored(data, final_block, &mut bits),
		}
	}
	let out = finish_stream(bits, last);
	debug_assert_eq!(out.len(), mixed_bytes);
	out
}

fn fixed_cost(tokens: &[u32]) -> usize {
	let mut bits = 3 + FIXED.0[END] as usize;
	for &token in tokens {
		if token & 0x8000_0000 == 0 {
			bits += FIXED.0[token as usize] as usize;
		} else {
			let len = ((token >> 16) & 0x1ff) as usize;
			let li = LEN_INDEX[len] as usize;
			let extra_len = if (8..28).contains(&li) { (li - 4) / 4 } else { 0 };
			let (_, _, db) = dist_info((token & 0xffff) as u16);
			bits += FIXED.0[257 + li] as usize + extra_len + 5 + db as usize;
		}
	}
	bits
}

fn plan_leaf(tokens: &[u32]) -> (Option<Tree>, usize) {
	let f = Frequencies::count(tokens);
	let tree = build_tree(&f);
	let dynamic = tree.code_bits(&f);
	let fixed = 3 + FIXED.0[END] as usize + weighted_bits(&FIXED.0, &f.lit)
		+ 5 * f.dist.iter().sum::<u32>() as usize;
	let whole = dynamic.min(fixed) + f.extra_bits();
	((dynamic <= fixed).then_some(tree), whole)
}


fn write_tokens_small(
	tokens: &[u32], bits: &mut Bits,
	lit_widths: &[u8; LIT_CODES], lit_codes: &[u16; LIT_CODES],
	dist_widths: &[u8; DIST_CODES], dist_codes: &[u16; DIST_CODES],
) {
	bits.write_words(|words| {
		for &token in tokens {
			let (code, width) = if token & 0x8000_0000 == 0 {
				(u64::from(lit_codes[token as usize]), lit_widths[token as usize])
			} else {
				let len = ((token >> 16) & 0x1ff) as usize;
				let li = LEN_INDEX[len] as usize;
				let sym = 257 + li;
				let width = lit_widths[sym];
				let extra_bits = if (8..28).contains(&li) { ((li - 4) / 4) as u8 } else { 0 };
				let len_code = u32::from(lit_codes[sym]) | (((len - BASE[li]) as u32) << width);
				let len_width = width + extra_bits;
				let (dc, de, db) = dist_info((token & 0xffff) as u16);
				let dw = dist_widths[dc as usize];
				let dc = u32::from(dist_codes[dc as usize]) | (u32::from(de) << dw);
				(u64::from(len_code) | (u64::from(dc) << len_width), len_width + dw + db)
			};
			words.put(code, width);
		}
		words.put(u64::from(lit_codes[END]), lit_widths[END]);
	});
}


fn lengths(freq: &[u32], max_bits: u8, lens: &mut [u8]) {
	if !simple_lengths(freq, max_bits, lens) {
		fast_lengths::into::<35>(freq, max_bits, lens);
	}
}

fn simple_lengths(freq: &[u32], max_bits: u8, lens: &mut [u8]) -> bool {
	let mut keys = [0u64; 288];
	let mut m = 0usize;
	for (sym, &f) in freq.iter().enumerate() {
		if f != 0 {
			keys[m] = ((f as u64) << 16) | sym as u64;
			m += 1;
		}
	}
	if m == 0 {
		return true;
	}
	if m == 1 {
		lens[(keys[0] & 0xffff) as usize] = 1;
		return true;
	}
	keys[..m].sort_unstable();
	let mut weights = [0u32; 576];
	let mut parent = [0u16; 576];
	let mut leaf_i = 0usize;
	let mut inner_i = m;
	let mut next = m;
	for _ in 0..m - 1 {
		let mut picks = [(0u16, 0u32); 2];
		for slot in &mut picks {
			let take_leaf = leaf_i < m
				&& (inner_i >= next || ((keys[leaf_i] >> 16) as u32) <= weights[inner_i]);
			if take_leaf {
				let w = (keys[leaf_i] >> 16) as u32;
				*slot = (leaf_i as u16, w);
				leaf_i += 1;
			} else {
				let idx = inner_i;
				inner_i += 1;
				*slot = (idx as u16, weights[idx]);
			}
		}
		let (a, wa) = picks[0];
		let (b, wb) = picks[1];
		weights[next] = wa + wb;
		parent[a as usize] = next as u16;
		parent[b as usize] = next as u16;
		next += 1;
	}
	parent[next - 1] = u16::MAX;
	for i in 0..m {
		let mut node = i;
		let mut depth = 0u8;
		while node != next - 1 {
			node = parent[node] as usize;
			depth += 1;
			if depth > max_bits {
				return false;
			}
		}
		lens[(keys[i] & 0xffff) as usize] = depth;
	}
	true
}

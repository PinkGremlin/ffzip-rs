use super::deflate::bits::Bits;
use super::deflate::{emit_block, encode_periodic, stored_blocks};
use super::matching::{Matcher, short_period};

const MATCH_TAG: u32 = 0x8000_0000;
const SKIP_AFTER: u32 = 64;

struct Tuning {
	depth: usize,
	nice: u16,
	lazy_depth: usize,
	lazy_max: u16,
	max_match: u16,
}

fn tuning(level: u32) -> Tuning {
	match level {
		0..=1 => Tuning { depth: 1, nice: 16, lazy_depth: 1, lazy_max: 0, max_match: 32 },
		2 => Tuning { depth: 2, nice: 16, lazy_depth: 1, lazy_max: 0, max_match: 64 },
		3 => Tuning { depth: 4, nice: 16, lazy_depth: 2, lazy_max: 32, max_match: 128 },
		4 => Tuning { depth: 6, nice: 24, lazy_depth: 2, lazy_max: 64, max_match: 258 },
		5 => Tuning { depth: 8, nice: 24, lazy_depth: 2, lazy_max: 128, max_match: 258 },
		6 => Tuning { depth: 10, nice: 32, lazy_depth: 4, lazy_max: 128, max_match: 258 },
		7 => Tuning { depth: 12, nice: 32, lazy_depth: 4, lazy_max: 258, max_match: 258 },
		8 => Tuning { depth: 14, nice: 32, lazy_depth: 4, lazy_max: 258, max_match: 258 },
		_ => Tuning { depth: 32, nice: 32, lazy_depth: 4, lazy_max: 258, max_match: 258 },
	}
}


pub(crate) struct Encoder {
	matcher: Matcher,
	tokens: Vec<u32>,
}

impl Encoder {
	pub(crate) fn new() -> Self {
		Self { matcher: Matcher::new(), tokens: Vec::new() }
	}

	pub(crate) fn encode(&mut self, input: &[u8], last: bool, level: u32) -> Vec<u8> {
		if let Some(period) = short_period(input) {
			return encode_periodic(input, period, last);
		}
		if input.len() < 4 {
			return stored_blocks(input, last);
		}

		self.matcher.reset();
		self.tokens.clear();
		let target = input.len() / 4 + 16;
		if self.tokens.capacity() < target {
			self.tokens.reserve(target - self.tokens.capacity());
		}
		let tune = tuning(level);
		let (mut pos, mut misses, mut matches) = (0usize, 0u32, 0usize);
		while pos + 4 <= input.len() {
			let mut best = self.matcher.search(input, pos, tune.depth, tune.nice);
			if best.len > tune.max_match {
				best.len = tune.max_match;
			}
			if best.len >= 3 && best.len <= tune.lazy_max && pos + 5 <= input.len() {
				let next =
					self.matcher.search_at(input, pos + 1, tune.lazy_depth, tune.nice);
				if next.saving > best.saving + 4 {
					self.tokens.push(input[pos] as u32);
					pos += 1;
					misses = 0;
					continue;
				}
			}

			if best.len >= 3 {
				self.tokens.push(
					MATCH_TAG | ((best.len as u32) << 16) | best.dist as u32,
				);
				matches += 1;
				misses = 0;
				let end = pos + best.len as usize;
				for i in pos + 1..end {
					if i + 4 <= input.len() {
						self.matcher.insert(input, i);
					}
				}
				pos = end;
				continue;
			}

			self.tokens.push(input[pos] as u32);
			misses += 1;
			if misses >= SKIP_AFTER {
				let start = pos + 1;
				let mut probe = pos + 4;
				let mut found = false;
				while probe + 4 <= input.len() {
					let mut hit = self.matcher.skip_probe(input, probe);
					if hit.len > tune.max_match {
						hit.len = tune.max_match;
					}
					if hit.len >= 4 {
						for &byte in &input[start..probe] {
							self.tokens.push(byte as u32);
						}
						self.tokens.push(
							MATCH_TAG | ((hit.len as u32) << 16) | hit.dist as u32,
						);
						matches += 1;
						let end = probe + hit.len as usize;
						for i in probe + 1..end {
							if i + 4 <= input.len() {
								self.matcher.insert(input, i);
							}
						}
						pos = end;
						found = true;
						break;
					}
					probe += 4;
				}
				if found {
					misses = 0;
					continue;
				}
				if matches == 0 {
					return stored_blocks(input, last);
				}
				for &byte in &input[start..] {
					self.tokens.push(byte as u32);
				}
				pos = input.len();
				break;
			}
			pos += 1;
		}


		while pos < input.len() {
			self.tokens.push(input[pos] as u32);
			pos += 1;
		}
		if matches == 0 {
			return stored_blocks(input, last);
		}
		let mut bits = Bits::new(input.len() / 2 + 64);
		emit_block(&self.tokens, last, &mut bits);
		if last {
			return bits.finish();
		}
		// Empty stored block marks the sync-flush boundary between chunks.
		bits.put(0, 3);
		let mut out = bits.finish();
		out.extend_from_slice(&[0, 0, 0xff, 0xff]);
		out
	}
}

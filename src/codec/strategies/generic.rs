use super::super::matching::Matcher;
use super::{MATCH_TAG, MIN_STORE_RUN, SKIP_AFTER, stored_detect};

pub(crate) struct Tuning {
	pub(crate) depth: usize,
	pub(crate) nice: u16,
	pub(crate) lazy_depth: usize,
	pub(crate) lazy_max: u16,
	pub(crate) max_match: u16,
}

pub(crate) fn tuning(level: u32) -> Tuning {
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

pub(crate) enum Step {
	Continue,
	Raw(usize, usize),
	Stored,
	Done,
}

#[inline(always)]
pub(crate) fn step(
	input: &[u8],
	pos: &mut usize,
	tune: &Tuning,
	matcher: &mut Matcher,
	tokens: &mut Vec<u32>,
	misses: &mut u32,
	matches: &mut usize,
) -> Step {
	let mut best = matcher.search(input, *pos, tune.depth, tune.nice);
	if best.len > tune.max_match {
		best.len = tune.max_match;
	}
	if best.len >= 3 && best.len <= tune.lazy_max && *pos + 5 <= input.len() {
		let next = matcher.search_at(input, *pos + 1, tune.lazy_depth, tune.nice);
		if next.saving > best.saving + 4 {
			tokens.push(input[*pos] as u32);
			*pos += 1;
			*misses = 0;
			return Step::Continue;
		}
	}

	if best.len >= 3 {
		tokens.push(MATCH_TAG | ((best.len as u32) << 16) | best.dist as u32);
		*matches += 1;
		*misses = 0;
		let start = *pos;
		let end = start + best.len as usize;
		for i in start + 1..end {
			if i + 4 <= input.len() {
				matcher.insert(input, i);
			}
		}
		*pos = end;
		return Step::Continue;
	}

	tokens.push(input[*pos] as u32);
	*misses += 1;
	if *misses >= SKIP_AFTER {
		let lit_start = *pos + 1 - *misses as usize;
		if let Some(end) = stored_detect(input, lit_start) {
			if end == input.len() && *matches == 0 {
				return Step::Stored;
			}
			for &byte in &input[*pos + 1..end] {
				tokens.push(byte as u32);
			}
			*pos = end;
			*misses = 0;
			if end - lit_start >= MIN_STORE_RUN {
				return Step::Raw(lit_start, end);
			}
			return Step::Continue;
		}
		let start = *pos + 1;
		let mut probe = *pos + 4;
		let mut found = false;
		while probe + 4 <= input.len() {
			let mut hit = matcher.skip_probe(input, probe);
			if hit.len > tune.max_match {
				hit.len = tune.max_match;
			}
			if hit.len >= 4 {
				for &byte in &input[start..probe] {
					tokens.push(byte as u32);
				}
				tokens.push(MATCH_TAG | ((hit.len as u32) << 16) | hit.dist as u32);
				*matches += 1;
				let end = probe + hit.len as usize;
				for i in probe + 1..end {
					if i + 4 <= input.len() {
						matcher.insert(input, i);
					}
				}
				*pos = end;
				found = true;
				break;
			}
			probe += 4;
		}
		if found {
			*misses = 0;
			return Step::Continue;
		}
		if *matches == 0 {
			return Step::Stored;
		}
		for &byte in &input[start..] {
			tokens.push(byte as u32);
		}
		*pos = input.len();
		return Step::Done;
	}
	*pos += 1;
	Step::Continue
}

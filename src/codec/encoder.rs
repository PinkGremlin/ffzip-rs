use super::deflate::{StoredRange, encode_blocks, encode_mixed, encode_periodic, stored_blocks};
use super::matching::{Matcher, short_period};
use super::strategies::{
	PERIOD_PROBE_INTERVAL, Step, periodic_detect, periodic_emit, step, tuning,
};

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
		let mut next_period_probe = 0usize;
		let mut unindexed_from: Option<usize> = None;
		let mut stored_ranges: Vec<StoredRange> = Vec::new();
		while pos + 4 <= input.len() {
			if pos >= next_period_probe {
				if let Some((period, end)) = periodic_detect(input, pos) {
					if unindexed_from.is_none() {
						unindexed_from = Some(pos);
					}
					matches += periodic_emit(
						input,
						pos,
						period,
						end,
						tune.max_match as usize,
						&mut self.tokens,
					);
					misses = 0;
					pos = end;
					next_period_probe = pos;
					continue;
				}
				next_period_probe = pos + PERIOD_PROBE_INTERVAL;
			}
			if let Some(gap_start) = unindexed_from.take() {
				self.matcher.reindex(input, gap_start, pos);
			}
			match step(
				input,
				&mut pos,
				&tune,
				&mut self.matcher,
				&mut self.tokens,
				&mut misses,
				&mut matches,
			) {
				Step::Continue => {}
				Step::Raw(start, end) => {
					let token_end = self.tokens.len();
					let token_start = token_end - (end - start);
					stored_ranges.push(StoredRange { token_start, token_end, start, end });
					next_period_probe = pos;
				}
				Step::Stored => return stored_blocks(input, last),
				Step::Done => break,
			}
		}
		while pos < input.len() {
			self.tokens.push(input[pos] as u32);
			pos += 1;
		}
		if matches == 0 {
			return stored_blocks(input, last);
		}
		if stored_ranges.is_empty() {
			encode_blocks(input, &self.tokens, last)
		} else {
			encode_mixed(input, &self.tokens, &stored_ranges, last)
		}
	}
}

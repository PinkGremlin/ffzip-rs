use super::MATCH_TAG;

const SAMPLE: usize = 64;
const MIN_RUN: usize = 256;
pub(crate) const PERIOD_PROBE_INTERVAL: usize = 1024;

pub(crate) fn detect(input: &[u8], pos: usize) -> Option<(usize, usize)> {
	if input.len() - pos < MIN_RUN {
		return None;
	}
	for period in 1..=4usize {
		let check_end = pos + period + SAMPLE;
		if input[pos + period..check_end] != input[pos..pos + SAMPLE] {
			continue;
		}
		let mut end = check_end;
		while end < input.len() && input[end] == input[end - period] {
			end += 1;
		}
		if end - pos >= MIN_RUN {
			return Some((period, end));
		}
	}
	None
}

#[inline]
pub(crate) fn emit(
	input: &[u8],
	pos: usize,
	period: usize,
	end: usize,
	max_len: usize,
	tokens: &mut Vec<u32>,
) -> usize {
	let mut cur = pos;
	if cur < period || input[cur - period..cur] != input[cur..cur + period] {
		for &byte in &input[cur..cur + period] {
			tokens.push(byte as u32);
		}
		cur += period;
	}
	let mut matches = 0usize;
	while end - cur >= 3 {
		let len = (end - cur).min(max_len);
		tokens.push(MATCH_TAG | ((len as u32) << 16) | period as u32);
		matches += 1;
		cur += len;
	}
	while cur < end {
		tokens.push(input[cur] as u32);
		cur += 1;
	}
	matches
}

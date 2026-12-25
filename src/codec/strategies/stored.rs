const SAMPLE: usize = 256;
const MIN_TAIL: usize = 64;
const MIN_RUN: usize = 256;
pub(crate) const MIN_STORE_RUN: usize = 1024;

fn distinct(window: &[u8]) -> usize {
	let mut bits = [0u64; 4];
	for &byte in window {
		bits[(byte >> 6) as usize] |= 1 << (byte & 63);
	}
	bits.iter().map(|word| word.count_ones() as usize).sum()
}

fn high_entropy(window: &[u8]) -> bool {
	distinct(window) * 100 >= window.len() * 55
}

pub(crate) fn detect(input: &[u8], pos: usize) -> Option<usize> {
	if input.len() - pos < MIN_RUN {
		return None;
	}
	let mut end = pos;
	while end < input.len() {
		let take = (input.len() - end).min(SAMPLE);
		if take < MIN_TAIL || !high_entropy(&input[end..end + take]) {
			break;
		}
		end += take;
	}
	(end - pos >= MIN_RUN).then_some(end)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn xorshift(state: &mut u32) -> u8 {
		*state ^= *state << 13;
		*state ^= *state >> 17;
		*state ^= *state << 5;
		(*state >> 24) as u8
	}

	#[test]
	fn detects_high_entropy_runs_only() {
		let mut state = 0x1234_5678u32;
		let mut random = vec![0u8; 1153];
		for byte in &mut random {
			*byte = xorshift(&mut state);
		}
		assert_eq!(detect(&random, 0), Some(random.len()));

		let text: Vec<u8> = b"the quick brown fox jumps over the lazy dog "
			.iter()
			.copied()
			.cycle()
			.take(4096)
			.collect();
		assert_eq!(detect(&text, 0), None);

		let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
		let base64: Vec<u8> = alphabet.iter().copied().cycle().take(4096).collect();
		assert_eq!(detect(&base64, 0), None);
	}
}

mod deflate;
mod encoder;
mod matching;
mod strategies;

pub(crate) use encoder::Encoder;

#[cfg(test)]
fn encode_repeated(input: &[u8], last: bool) -> Option<Vec<u8>> {
	let period = matching::short_period(input)?;
	Some(deflate::encode_periodic(input, period, last))
}

#[cfg(test)]
mod tests {
	use super::encode_repeated;
	use super::Encoder;
	use flate2::read::DeflateDecoder;
	use flate2::{Compress, Compression, FlushCompress, Status};
	use std::io::Read;

	fn decode(data: &[u8]) -> Vec<u8> {
		let mut out = Vec::new();
		DeflateDecoder::new(data).read_to_end(&mut out).unwrap();
		out
	}

	#[test]
	fn periodic_encoder_handles_all_match_tails() {
		for period in 1..=4 {
			let pattern = [0, 0xff, 37, 0x80];
			for tail in 0..258 {
				let len = period + 258 * 64 + tail;
				let input: Vec<_> = pattern[..period].iter().copied().cycle().take(len).collect();
				let encoded = encode_repeated(&input, true).unwrap();
				assert_eq!(decode(&encoded), input);
			}
		}
	}

	#[test]
	fn periodic_chunks_can_surround_a_zlib_chunk() {
		let a = [0xa5; 32768];
		let mut middle: Vec<_> = (0..32768).map(|n| (n % 251) as u8).collect();
		middle[..64].fill(0);
		let c: Vec<_> = [1, 2, 3, 4].into_iter().cycle().take(65536).collect();
		assert!(encode_repeated(&middle, false).is_none());

		let mut z = Compress::new(Compression::best(), false);
		let mut compressed = Vec::with_capacity(middle.len() + 64);
		assert_eq!(
			z.compress_vec(&middle, &mut compressed, FlushCompress::Sync).unwrap(),
			Status::Ok
		);
		assert_eq!(z.total_in(), middle.len() as u64);
		let mut encoded = encode_repeated(&a, false).unwrap();
		encoded.extend_from_slice(&compressed);
		encoded.extend_from_slice(&encode_repeated(&c, true).unwrap());

		let expected = [&a[..], &middle, &c].concat();
		assert_eq!(decode(&encoded), expected);
	}


	#[test]
	fn general_encoder_roundtrips_mixed_chunks() {
		let mut input = Vec::new();
		let row = b"alpha=123,beta=456,gamma=abcdefghijklmnop\n";
		while input.len() < 1 << 20 {
			input.extend_from_slice(row);
		}
		input.truncate(1 << 20);
		let mut state = 0x1234_5678u32;
		for _ in 0..1 << 20 {
			state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
			input.push((state >> 24) as u8);
		}
		while input.len() < 2 * (1 << 20) + 100_003 {
			input.extend_from_slice(b"repeated report entry with different padding 00000001\n");
		}

		for level in [1, 6, 9] {
			let mut encoder = Encoder::new();
			let mut encoded = Vec::new();
			let chunks: Vec<_> = input.chunks(1 << 20).collect();
			for (i, chunk) in chunks.iter().enumerate() {
				encoded.extend_from_slice(&encoder.encode(chunk, i + 1 == chunks.len(), level));
			}
			assert_eq!(decode(&encoded), input, "level {level}");
		}
	}

	#[test]
	fn general_encoder_handles_tiny_inputs() {
		let mut encoder = Encoder::new();
		for input in [&b""[..], b"a", b"abc", b"abcd", b"hello world, hello world"] {
			let encoded = encoder.encode(input, true, 9);
			assert_eq!(decode(&encoded), input);
		}
	}

	#[test]
	fn general_encoder_handles_local_periodic_regions() {
		let mut input = Vec::new();
		for i in 0..8 {
			input.resize(input.len() + 4096, [0u8, 0xff, 0x37][i % 3]);
			for n in 0..4096 {
				input.push(b"ABCD"[n % 4]);
			}
			let mut state = 0x1234_5678u32;
			for _ in 0..1024 {
				state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
				input.push((state >> 24) as u8);
			}
		}
		let mut encoder = Encoder::new();
		for level in [1, 6, 9] {
			let encoded = encoder.encode(&input, true, level);
			assert_eq!(decode(&encoded), input, "level {level}");
		}
	}
}

#[cfg(test)]
mod stored_tests {
	use super::Encoder;
	use flate2::read::DeflateDecoder;
	use std::io::Read;

	fn decode(data: &[u8]) -> Vec<u8> {
		let mut out = Vec::new();
		DeflateDecoder::new(data).read_to_end(&mut out).unwrap();
		out
	}

	fn append_noise(out: &mut Vec<u8>, len: usize, mut state: u32) {
		for _ in 0..len {
			state ^= state << 13;
			state ^= state >> 17;
			state ^= state << 5;
			out.push((state >> 24) as u8);
		}
	}

	#[test]
	fn general_encoder_handles_local_stored_regions() {
		let mut input = Vec::new();
		for i in 0..8 {
			let text = b"repeated report entry with different padding 00000001\n";
			for n in 0..(1200 + i * 137) {
				input.extend_from_slice(text);
				if n % 17 == 0 {
					input.extend_from_slice(format!("row {n}\n").as_bytes());
				}
			}
			append_noise(&mut input, if i % 2 == 0 { 2048 } else { 3073 }, 0x1234_5678 + i as u32);
		}
		let mut encoder = Encoder::new();
		for level in [1, 6, 9] {
			let encoded = encoder.encode(&input, true, level);
			assert_eq!(decode(&encoded), input, "level {level}");
			let again = encoder.encode(&input, true, level);
			assert_eq!(encoded, again, "deterministic level {level}");
		}
	}

	#[test]
	fn general_encoder_handles_large_stored_regions() {
		let mut input = Vec::new();
		let row = b"alpha=123,beta=456,gamma=abcdefghijklmnop\n";
		for _ in 0..8000 {
			input.extend_from_slice(row);
		}
		append_noise(&mut input, 150_000, 0x9e37_79b9);
		for _ in 0..8000 {
			input.extend_from_slice(row);
		}
		let mut encoder = Encoder::new();
		for level in [1, 6, 9] {
			let encoded = encoder.encode(&input, true, level);
			assert_eq!(decode(&encoded), input, "level {level}");
			assert!(encoded.len() < input.len() / 2, "level {level}: {}", encoded.len());
		}
	}
}

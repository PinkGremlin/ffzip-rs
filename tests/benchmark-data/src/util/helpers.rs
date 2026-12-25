pub fn checksum(bytes: &[u8]) -> u32 {
	let mut hash = 0x811c_9dc5u32;
	for &byte in bytes {
		hash ^= u32::from(byte);
		hash = hash.wrapping_mul(0x0100_0193);
	}
	hash
}

pub fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
	while value >= 0x80 {
		out.push((value as u8) | 0x80);
		value >>= 7;
	}
	out.push(value as u8);
}

pub fn decode_varint(bytes: &[u8]) -> Result<(u64, usize), String> {
	let mut value = 0u64;
	let mut shift = 0u32;
	for (index, &byte) in bytes.iter().enumerate() {
		if shift >= 64 {
			return Err("varint overflow".to_string());
		}
		value |= u64::from(byte & 0x7f) << shift;
		if byte & 0x80 == 0 {
			return Ok((value, index + 1));
		}
		shift += 7;
	}
	Err("truncated varint".to_string())
}

pub fn normalize_path(input: &str) -> String {
	let mut parts = Vec::new();
	for part in input.replace('\\', "/").split('/') {
		match part {
			"" | "." => {}
			".." => {
				parts.pop();
			}
			other => parts.push(other),
		}
	}
	parts.join("/")
}

pub fn chunk_sizes(total: usize, limit: usize) -> Vec<usize> {
	if limit == 0 {
		return Vec::new();
	}
	let full = total / limit;
	let remainder = total % limit;
	let mut sizes = vec![limit; full];
	if remainder > 0 {
		sizes.push(remainder);
	}
	sizes
}

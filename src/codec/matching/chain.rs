use super::super::deflate::format::match_bits;

const HASH_BITS: u32 = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;
const WINDOW: usize = 1 << 15;
const NONE: u32 = u32::MAX;
const SLOT_MASK: usize = 0xffff;

#[derive(Clone, Copy, Default)]
pub(crate) struct Match {
	pub(crate) len: u16,
	pub(crate) dist: u16,
	pub(crate) saving: i32,
}

pub(crate) struct Matcher {
	head: Vec<u32>,
	links: Vec<u32>,
	long: Vec<u32>,
	recent3: Vec<[u32; 2]>,
}

#[inline]
fn word4(x: &[u8], pos: usize) -> u32 {
	u32::from_le_bytes(x[pos..pos + 4].try_into().unwrap())
}

#[inline]
fn word8(x: &[u8], pos: usize) -> u64 {
	u64::from_le_bytes(x[pos..pos + 8].try_into().unwrap())
}

#[inline]
fn hash4(x: u32) -> usize {
	(x.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize
}

#[inline]
fn hash3(x: u32) -> usize {
	(x.wrapping_mul(0x1e35_a7bd) >> (32 - HASH_BITS)) as usize
}

#[inline]
fn hash8(x: u64) -> usize {
	(x.wrapping_mul(0xcf1b_bcdc_b7a5_6463) >> (64 - HASH_BITS)) as usize
}

#[inline]
fn probe(x: &[u8], cur: usize, prev: u32, seed: u32, best: &mut Match) {
	let old = prev as usize;
	if old >= cur || cur - old > WINDOW || word4(x, old) != seed {
		return;
	}
	let max_len = (x.len() - cur).min(258);
	let mut len = 4usize;
	while len + 8 <= max_len {
		let diff = word8(x, cur + len) ^ word8(x, old + len);
		if diff != 0 {
			len += (diff.trailing_zeros() / 8) as usize;
			break;
		}
		len += 8;
	}
	while len < max_len && x[cur + len] == x[old + len] {
		len += 1;
	}
	let distance = cur - old;
	let saving = (len * 8) as i32 - match_bits(len, distance) as i32;
	if saving > best.saving || (saving == best.saving && distance < best.dist as usize) {
		*best = Match { len: len as u16, dist: distance as u16, saving };
	}
}

#[inline]
fn probe3(x: &[u8], cur: usize, prev: u32, seed3: u32, best: &mut Match) {
	let old = prev as usize;
	if old >= cur || cur - old > 64 || (word4(x, old) & 0x00ff_ffff) != seed3 {
		return;
	}
	let distance = cur - old;
	let saving = 24 - match_bits(3, distance) as i32;
	if saving > best.saving || (saving == best.saving && distance < best.dist as usize) {
		*best = Match { len: 3, dist: distance as u16, saving };
	}
}

impl Matcher {
	pub(crate) fn new() -> Self {
		Self {
			head: vec![NONE; HASH_SIZE],
			links: vec![NONE; 1 << 16],
			long: vec![NONE; HASH_SIZE],
			recent3: vec![[NONE; 2]; HASH_SIZE],
		}
	}

	pub(crate) fn reset(&mut self) {
		self.head.fill(NONE);
		self.long.fill(NONE);
		self.recent3.fill([NONE; 2]);
	}

	#[inline]
	pub(crate) fn insert(&mut self, x: &[u8], pos: usize) {
		let seed = word4(x, pos);
		let key = hash4(seed);
		self.links[pos & SLOT_MASK] = self.head[key];
		self.head[key] = pos as u32;
		let h3 = hash3(seed & 0x00ff_ffff);
		let old3 = self.recent3[h3];
		self.recent3[h3] = [pos as u32, old3[0]];
	}


	pub(crate) fn search(
		&mut self,
		x: &[u8],
		pos: usize,
		depth: usize,
		nice: u16,
	) -> Match {
		let seed = word4(x, pos);
		let key = hash4(seed);
		let old_recent = self.head[key];
		self.links[pos & SLOT_MASK] = old_recent;
		self.head[key] = pos as u32;
		let h3 = hash3(seed & 0x00ff_ffff);
		let old3 = self.recent3[h3];
		self.recent3[h3] = [pos as u32, old3[0]];
		let mut long_old = NONE;
		if pos + 8 <= x.len()
			&& old_recent != NONE
			&& (old_recent as usize) < pos
			&& pos - old_recent as usize <= WINDOW
			&& word4(x, old_recent as usize) == seed
		{
			let slot = &mut self.long[hash8(word8(x, pos))];
			long_old = *slot;
			*slot = pos as u32;
		}

		let mut best = Match::default();
		let mut node = old_recent;
		let mut walked = 0;
		while node != NONE && walked < depth {
			let old = node as usize;
			if old >= pos || pos - old > WINDOW {
				break;
			}
			probe(x, pos, node, seed, &mut best);
			walked += 1;
			if best.len >= nice {
				break;
			}
			node = self.links[old & SLOT_MASK];
		}
		if best.len < 24 && long_old != old_recent {
			probe(x, pos, long_old, seed, &mut best);
		}
		if best.saving < 8 {
			let seed3 = seed & 0x00ff_ffff;
			probe3(x, pos, old3[0], seed3, &mut best);
			probe3(x, pos, old3[1], seed3, &mut best);
		}
		best
	}

	pub(crate) fn search_at(
		&self,
		x: &[u8],
		pos: usize,
		depth: usize,
		nice: u16,
	) -> Match {
		if pos + 4 > x.len() {
			return Match::default();
		}
		let seed = word4(x, pos);
		let mut best = Match::default();
		let mut node = self.head[hash4(seed)];
		let mut walked = 0;
		while node != NONE && walked < depth {
			let old = node as usize;
			if old >= pos || pos - old > WINDOW {
				break;
			}
			probe(x, pos, node, seed, &mut best);
			walked += 1;
			if best.len >= nice {
				break;
			}
			node = self.links[old & SLOT_MASK];
		}
		if best.len < 24 && pos + 8 <= x.len() {
			probe(x, pos, self.long[hash8(word8(x, pos))], seed, &mut best);
		}
		if best.saving < 8 {
			let seed3 = seed & 0x00ff_ffff;
			let slots = self.recent3[hash3(seed3)];
			probe3(x, pos, slots[0], seed3, &mut best);
			probe3(x, pos, slots[1], seed3, &mut best);
		}
		best
	}

	#[inline]
	pub(crate) fn skip_probe(&mut self, x: &[u8], pos: usize) -> Match {
		let seed = word4(x, pos);
		let key = hash4(seed);
		let prev = self.head[key];
		self.links[pos & SLOT_MASK] = prev;
		self.head[key] = pos as u32;
		let h3 = hash3(seed & 0x00ff_ffff);
		let old3 = self.recent3[h3];
		self.recent3[h3] = [pos as u32, old3[0]];
		let mut best = Match::default();
		probe(x, pos, prev, seed, &mut best);
		best
	}
}

use std::ops::{Deref, DerefMut, Index, IndexMut};
use super::super::deflate::format::match_saving;

const HASH_BITS: u32 = 16;
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH3_BITS: u32 = 15;
const HASH3_SIZE: usize = 1 << HASH3_BITS;
const WINDOW: usize = 1 << 15;
const NONE: u32 = u32::MAX;
const SLOT_MASK: usize = 0xffff;
const GEN_SHIFT: u32 = 20;
const POS_MASK: u32 = (1 << 20) - 1;
const GEN_LIMIT: u32 = 1 << 12;

#[derive(Clone, Copy, Default)]
pub(crate) struct Match {
	pub(crate) len: u16,
	pub(crate) dist: u16,
	pub(crate) saving: i32,
}

struct Table<T>(Vec<T>);

impl<T> Table<T> {
	fn new(data: Vec<T>) -> Self {
		Self(data)
	}
}

impl<T> Deref for Table<T> {
	type Target = [T];
	fn deref(&self) -> &[T] {
		&self.0
	}
}

impl<T> DerefMut for Table<T> {
	fn deref_mut(&mut self) -> &mut [T] {
		&mut self.0
	}
}

// Indices are masked or shifted hashes; debug builds still check bounds.
impl<T> Index<usize> for Table<T> {
	type Output = T;
	#[inline(always)]
	fn index(&self, index: usize) -> &T {
		debug_assert!(index < self.0.len());
		unsafe { self.0.get_unchecked(index) }
	}
}

impl<T> IndexMut<usize> for Table<T> {
	#[inline(always)]
	fn index_mut(&mut self, index: usize) -> &mut T {
		debug_assert!(index < self.0.len());
		unsafe { self.0.get_unchecked_mut(index) }
	}
}

pub(crate) struct Matcher {
	head: Table<u32>,
	links: Table<u32>,
	long: Table<u32>,
	recent3: Table<[u32; 2]>,
	generation: u32,
}

// Call sites bound pos, so these unaligned loads stay inside x.
#[inline(always)]
fn word4(x: &[u8], pos: usize) -> u32 {
	unsafe { x.as_ptr().add(pos).cast::<u32>().read_unaligned().to_le() }
}

#[inline(always)]
fn word8(x: &[u8], pos: usize) -> u64 {
	unsafe { x.as_ptr().add(pos).cast::<u64>().read_unaligned().to_le() }
}

#[inline]
fn hash4(x: u32) -> usize {
	(x.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize
}

#[inline]
fn hash3(x: u32) -> usize {
	(x.wrapping_mul(0x1e35_a7bd) >> (32 - HASH3_BITS)) as usize
}

#[inline]
fn hash8(x: u64) -> usize {
	(x.wrapping_mul(0xcf1b_bcdc_b7a5_6463) >> (64 - HASH_BITS)) as usize
}

#[inline(always)]
fn match_length(x: &[u8], cur: usize, old: usize, max_len: usize) -> usize {
	let ptr = x.as_ptr();
	let mut len = 4usize;
	unsafe {
		while len + 8 <= max_len {
			let diff = ptr.add(cur + len).cast::<u64>().read_unaligned().to_le()
				^ ptr.add(old + len).cast::<u64>().read_unaligned().to_le();
			if diff != 0 {
				return len + (diff.trailing_zeros() / 8) as usize;
			}
			len += 8;
		}
		while len < max_len && *ptr.add(cur + len) == *ptr.add(old + len) {
			len += 1;
		}
	}
	len
}

// Callers ensure `old < cur`, `cur - old <= WINDOW`, and `cur + 4 <= x.len()`.
#[inline(always)]
fn probe_at(x: &[u8], cur: usize, old: usize, seed: u32, best: &mut Match) {
	if word4(x, old) != seed {
		return;
	}
	let max_len = (x.len() - cur).min(258);
	let len = match_length(x, cur, old, max_len);
	let distance = cur - old;
	let saving = match_saving(len, distance);
	if saving > best.saving || (saving == best.saving && distance < best.dist as usize) {
		*best = Match { len: len as u16, dist: distance as u16, saving };
	}
}

// Chain nodes are ordered nearest-to-farthest, so later distances strictly increase.
#[inline(always)]
fn probe_chain_at(x: &[u8], cur: usize, old: usize, distance: usize, seed: u32, best: &mut Match) {
	if word4(x, old) != seed {
		return;
	}
	let max_len = (x.len() - cur).min(258);
	let len = match_length(x, cur, old, max_len);
	if len <= best.len as usize {
		return;
	}
	let saving = match_saving(len, distance);
	if saving > best.saving {
		*best = Match { len: len as u16, dist: distance as u16, saving };
	}
}

// Skip-path probe: the caller only uses len and dist, never the saving.
#[inline(always)]
fn probe_skip(x: &[u8], cur: usize, old: usize, seed: u32) -> Match {
	if word4(x, old) != seed {
		return Match::default();
	}
	let max_len = (x.len() - cur).min(258);
	let len = match_length(x, cur, old, max_len);
	Match { len: len as u16, dist: (cur - old) as u16, saving: 0 }
}

#[inline(always)]
fn probe3(x: &[u8], cur: usize, prev: u32, seed3: u32, best: &mut Match) -> bool {
	let old = prev as usize;
	if old >= cur || cur - old > 64 || (word4(x, old) & 0x00ff_ffff) != seed3 {
		return false;
	}
	let distance = cur - old;
	let saving = match_saving(3, distance);
	if saving > best.saving || (saving == best.saving && distance < best.dist as usize) {
		*best = Match { len: 3, dist: distance as u16, saving };
	}
	true
}

impl Matcher {
	pub(crate) fn new() -> Self {
		Self {
			head: Table::new(vec![0; HASH_SIZE]),
			links: Table::new(vec![0; 1 << 16]),
			long: Table::new(vec![0; HASH_SIZE]),
			recent3: Table::new(vec![[0; 2]; HASH3_SIZE]),
			generation: 0,
		}
	}

	pub(crate) fn reset(&mut self) {
		self.generation += 1;
		if self.generation >= GEN_LIMIT {
			self.head.fill(0);
			self.long.fill(0);
			self.recent3.fill([0; 2]);
			self.generation = 1;
		}
	}

	pub(crate) fn reindex(&mut self, x: &[u8], from: usize, to: usize) {
		let start = from.max(to.saturating_sub(WINDOW));
		for i in start..to {
			if i + 4 <= x.len() {
				self.insert(x, i);
			}
		}
	}

	#[inline(always)]
	fn pack(&self, pos: usize) -> u32 {
		(self.generation << GEN_SHIFT) | pos as u32
	}

	#[inline(always)]
	fn unpack(&self, value: u32) -> u32 {
		let mask = 0u32.wrapping_sub(u32::from(value >> GEN_SHIFT == self.generation));
		(value & POS_MASK) | !mask
	}

	#[inline]
	pub(crate) fn insert(&mut self, x: &[u8], pos: usize) {
		let seed = word4(x, pos);
		let key = hash4(seed);
		self.links[pos & SLOT_MASK] = self.head[key];
		self.head[key] = self.pack(pos);
		let h3 = hash3(seed & 0x00ff_ffff);
		let old3 = self.recent3[h3];
		self.recent3[h3] = [self.pack(pos), old3[0]];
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
		let old_recent = self.unpack(self.head[key]);
		self.links[pos & SLOT_MASK] = self.head[key];
		self.head[key] = self.pack(pos);
		let h3 = hash3(seed & 0x00ff_ffff);
		let old3 = self.recent3[h3];
		self.recent3[h3] = [self.pack(pos), old3[0]];
		let mut long_old = NONE;
		if pos + 8 <= x.len()
			&& (old_recent as usize) < pos
			&& pos - old_recent as usize <= WINDOW
			&& word4(x, old_recent as usize) == seed
		{
			let h8 = hash8(word8(x, pos));
			long_old = self.unpack(self.long[h8]);
			self.long[h8] = self.pack(pos);
		}

		let mut best = Match::default();
		let mut node = old_recent;
		let mut walked = 0;
		while node != NONE && walked < depth {
			let old = node as usize;
			debug_assert!(old < pos);
			let distance = pos - old;
			if distance > WINDOW {
				break;
			}
			probe_chain_at(x, pos, old, distance, seed, &mut best);
			walked += 1;
			if best.len >= nice {
				break;
			}
			node = self.unpack(self.links[old & SLOT_MASK]);
		}
		if best.len < 258 && long_old != old_recent {
			let old = long_old as usize;
			if old < pos && pos - old <= WINDOW {
				probe_at(x, pos, old, seed, &mut best);
			}
		}
		if best.saving < 8 {
			let seed3 = seed & 0x00ff_ffff;
			if !probe3(x, pos, self.unpack(old3[0]), seed3, &mut best) {
				probe3(x, pos, self.unpack(old3[1]), seed3, &mut best);
			}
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
		let mut node = self.unpack(self.head[hash4(seed)]);
		let mut walked = 0;
		while node != NONE && walked < depth {
			let old = node as usize;
			debug_assert!(old < pos);
			let distance = pos - old;
			if distance > WINDOW {
				break;
			}
			probe_chain_at(x, pos, old, distance, seed, &mut best);
			walked += 1;
			if best.len >= nice {
				break;
			}
			node = self.unpack(self.links[old & SLOT_MASK]);
		}
		if best.len < 258 && pos + 8 <= x.len() {
			let old = self.unpack(self.long[hash8(word8(x, pos))]) as usize;
			if old < pos && pos - old <= WINDOW {
				probe_at(x, pos, old, seed, &mut best);
			}
		}
		if best.saving < 8 {
			let seed3 = seed & 0x00ff_ffff;
			let slots = self.recent3[hash3(seed3)];
			if !probe3(x, pos, self.unpack(slots[0]), seed3, &mut best) {
				probe3(x, pos, self.unpack(slots[1]), seed3, &mut best);
			}
		}
		best
	}

	#[inline]
	pub(crate) fn skip_probe(&mut self, x: &[u8], pos: usize) -> Match {
		let seed = word4(x, pos);
		let key = hash4(seed);
		let prev = self.unpack(self.head[key]);
		self.links[pos & SLOT_MASK] = self.head[key];
		self.head[key] = self.pack(pos);
		let h3 = hash3(seed & 0x00ff_ffff);
		let old3 = self.recent3[h3];
		self.recent3[h3] = [self.pack(pos), old3[0]];
		let old = prev as usize;
		if old < pos && pos - old <= WINDOW {
			probe_skip(x, pos, old, seed)
		} else {
			Match::default()
		}
	}
}

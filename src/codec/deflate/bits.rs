pub(crate) struct Bits {
	bytes: Vec<u8>,
	bits: u32,
	used: u8,
}

impl Bits {
	pub(crate) fn new(cap: usize) -> Self {
		Self { bytes: Vec::with_capacity(cap), bits: 0, used: 0 }
	}

	#[inline(always)]
	pub(crate) fn put(&mut self, value: u16, width: u8) {
		self.bits |= (value as u32) << self.used;
		let used = self.used + width;
		self.used = used & 7;
		if used >= 16 {
			self.bytes.push(self.bits as u8);
			self.bytes.push((self.bits >> 8) as u8);
			self.bits >>= 16;
		} else if used >= 8 {
			self.bytes.push(self.bits as u8);
			self.bits >>= 8;
		}
	}

	pub(crate) fn zeros(&mut self, count: usize) {
		let total = count + self.used as usize;
		if total >= 8 {
			self.bytes.push(self.bits as u8);
			self.bytes.resize(self.bytes.len() + total / 8 - 1, 0);
			self.bits = 0;
		}
		self.used = (total % 8) as u8;
	}

	// Emit whole words without changing the bit offset seen by the block writer.
	pub(crate) fn write_words(&mut self, write: impl FnOnce(&mut WordWriter<'_>)) {
		let mut writer = WordWriter {
			out: &mut self.bytes,
			pending: u64::from(self.bits),
			used: self.used,
		};
		write(&mut writer);
		let whole = writer.used & !7;
		writer.out.extend_from_slice(&writer.pending.to_le_bytes()[..usize::from(whole / 8)]);
		self.bits = (writer.pending >> whole) as u32;
		self.used = writer.used & 7;
	}

	pub(crate) fn align(&mut self) {
		if self.used != 0 {
			self.bytes.push(self.bits as u8);
			self.bits = 0;
			self.used = 0;
		}
	}

	pub(crate) fn put_raw(&mut self, data: &[u8]) {
		debug_assert_eq!(self.used, 0);
		debug_assert_eq!(self.bits, 0);
		self.bytes.extend_from_slice(data);
	}
	pub(crate) fn finish(mut self) -> Vec<u8> {
		if self.used != 0 {
			self.bytes.push(self.bits as u8);
		}
		self.bytes
	}
}

pub(crate) struct WordWriter<'a> {
	out: &'a mut Vec<u8>,
	pending: u64,
	used: u8,
}

impl WordWriter<'_> {
	#[inline(always)]
	pub(crate) fn put(&mut self, value: u64, width: u8) {
		debug_assert!(width < 64 && value >> width == 0);
		let combined = self.pending | (value << self.used);
		let total = self.used + width;
		self.pending = if total >= 64 {
			self.out.extend_from_slice(&combined.to_le_bytes());
			value >> (64 - self.used)
		} else {
			combined
		};
		self.used = total & 63;
	}
}

#[cfg(test)]
mod tests {
	use super::Bits;

	#[test]
	fn word_writes_match_small_writes_at_every_alignment() {
		for offset in 0..8 {
			let mut a = Bits::new(0);
			let mut b = Bits::new(0);
			a.put(0xff >> (8 - offset), offset);
			b.put(0xff >> (8 - offset), offset);
			b.write_words(|words| {
				for width in 1..=48 {
					let value = 0xdead_beef_1234u64 & ((1 << width) - 1);
					words.put(value, width);
					for shift in (0..width).step_by(8) {
						let n = (width - shift).min(8);
						a.put(((value >> shift) & ((1 << n) - 1)) as u16, n);
					}
				}
			});
			a.put(5, 3);
			b.put(5, 3);
			assert_eq!(a.finish(), b.finish());
		}
	}
}

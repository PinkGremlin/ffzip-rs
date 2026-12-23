pub(crate) struct Bits {
	bytes: Vec<u8>,
	bits: u32,
	used: u8,
}

impl Bits {
	pub(crate) fn new(cap: usize) -> Self {
		Self { bytes: Vec::with_capacity(cap), bits: 0, used: 0 }
	}

	pub(crate) fn put(&mut self, value: u16, width: u8) {
		self.bits |= (value as u32) << self.used;
		self.used += width;
		while self.used >= 8 {
			self.bytes.push(self.bits as u8);
			self.bits >>= 8;
			self.used -= 8;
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

	pub(crate) fn finish(mut self) -> Vec<u8> {
		if self.used != 0 {
			self.bytes.push(self.bits as u8);
		}
		self.bytes
	}
}

pub(crate) const END: usize = 256;
pub(crate) const LIT_CODES: usize = 286;
pub(crate) const DIST_CODES: usize = 30;
pub(crate) const MAX_MATCH: usize = 258;
pub(crate) const BASE: [usize; 29] = [
	3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
	131, 163, 195, 227, 258,
];
pub(crate) const ORDER: [usize; 19] = [
	16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

const fn len_index_table() -> [u8; 259] {
	let mut table = [0u8; 259];
	let mut code = 0usize;
	let mut len = 3usize;
	while len <= MAX_MATCH {
		if code + 1 < BASE.len() && BASE[code + 1] <= len {
			code += 1;
		}
		table[len] = code as u8;
		len += 1;
	}
	table
}

pub(crate) const LEN_INDEX: [u8; 259] = len_index_table();

const fn length_cost_table() -> [u8; 259] {
	let mut table = [0u8; 259];
	let mut len = 3usize;
	while len <= MAX_MATCH {
		let i = LEN_INDEX[len] as usize;
		let code = if i <= 22 { 7 } else { 8 };
		let extra = if i < 8 || i == 28 { 0 } else { (i - 4) / 4 };
		table[len] = (code + extra) as u8;
		len += 1;
	}
	table
}

const LEN_COST: [u8; 259] = length_cost_table();

const fn saving_base_table() -> [i16; 259] {
	let mut table = [0i16; 259];
	let mut len = 3usize;
	while len <= MAX_MATCH {
		table[len] = (len * 8) as i16 - LEN_COST[len] as i16 - 5;
		len += 1;
	}
	table
}

const SAVING_BASE: [i16; 259] = saving_base_table();

#[inline]
pub(crate) fn match_saving(len: usize, dist: usize) -> i32 {
	let dist_extra = if dist <= 4 { 0 } else { (dist - 1).ilog2() as i32 - 1 };
	SAVING_BASE[len] as i32 - dist_extra
}

#[inline]
pub(crate) fn dist_info(dist: u16) -> (u8, u16, u8) {
	let d = dist as u32 - 1;
	if d < 4 {
		return (d as u8, d as u16, 0);
	}
	let bit = 31 - d.leading_zeros();
	let symbol = (bit * 2 + ((d >> (bit - 1)) & 1)) as u8;
	let extra_bits = (bit - 1) as u8;
	let extra = d & ((1u32 << extra_bits) - 1);
	(symbol, extra as u16, extra_bits)
}

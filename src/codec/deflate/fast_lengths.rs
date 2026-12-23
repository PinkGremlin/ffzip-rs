const SHIFT: u32 = 18;
const SYM: u64 = 511;
const MASK: u64 = (1 << SHIFT) - 1;
const INF: u64 = u64::MAX;

fn fill<const N: usize, const MODE: u8>(freq: &[u32], max_bits: u8, lens: &mut [u8]) {
	assert!(freq.len() + 2 <= N && freq.len() <= 288 && lens.len() == freq.len());
	assert!((1..=15).contains(&max_bits));
	lens.fill(0);
	let mut keys = [0u64; N];
	let mut m = 0;
	let mut minimum = u32::MAX;
	let mut second = u32::MAX;
	let mut maximum = 0;
	let mut small = 0usize;
	for (sym, &f) in freq.iter().enumerate() {
		if f == 0 {
			continue;
		}
		keys[m] = ((f as u64) << SHIFT) | sym as u64;
		m += 1;
		if MODE & 2 != 0 {
			if f < minimum {
				second = minimum;
				minimum = f;
			} else if f < second {
				second = f;
			}
			maximum = maximum.max(f);
		}
		if MODE & 1 != 0 {
			small += usize::from(f <= 64);
		}
	}
	if m == 0 {
		return;
	}
	if m == 1 {
		lens[(keys[0] & SYM) as usize] = 1;
		return;
	}
	assert!(m <= 1usize << max_bits);
	if MODE & 2 != 0 && minimum as u64 + second as u64 >= maximum as u64 {
		let h = m.ilog2() as u8;
		let long = 2 * (m - (1usize << h));
		if long > 0 && minimum != maximum {
			keys[..m].select_nth_unstable(long);
		}
		for &k in &keys[..long] {
			lens[(k & SYM) as usize] = h + 1;
		}
		for &k in &keys[long..m] {
			lens[(k & SYM) as usize] = h;
		}
		return;
	}
	if MODE & 16 != 0 && m >= 48 {
		let mut c = [0u16; 65];
		for &w in freq {
			c[(w as usize).min(64)] += 1;
		}
		let mut offset = 0u16;
		for p in &mut c[1..] {
			let count = *p;
			*p = offset;
			offset += count;
		}
		let high = c[64] as usize;
		for (sym, &w) in freq.iter().enumerate() {
			if w != 0 {
				let j = (w as usize).min(64);
				let pos = c[j] as usize;
				c[j] += 1;
				keys[pos] = ((w as u64) << SHIFT) | sym as u64;
			}
		}
		keys[high..m].sort_unstable();
	} else if MODE & 1 != 0 && m >= 48 && small * 4 >= m * 3 {
		let mut counts = [0usize; 65];
		for &k in &keys[..m] {
			let w = (k >> SHIFT) as usize;
			if w <= 64 {
				counts[w] += 1;
			}
		}
		let mut offset = 0;
		for c in &mut counts {
			let n = *c;
			*c = offset;
			offset += n;
		}
		let mut tmp = [0u64; N];
		let mut big = small;
		for &k in &keys[..m] {
			let w = (k >> SHIFT) as usize;
			if w <= 64 {
				let i = &mut counts[w];
				tmp[*i] = k;
				*i += 1;
			} else {
				tmp[big] = k;
				big += 1;
			}
		}
		tmp[small..m].sort_unstable();
		keys[..m].copy_from_slice(&tmp[..m]);
	} else {
		keys[..m].sort_unstable();
	}
	keys[m] = INF;
	keys[m + 1] = INF;
	let pair = |x: u64, y: u64| (x & !MASK) + (y & !MASK);
	let (mut leaf, mut inner, mut e) = (0usize, 0usize, 0usize);
	let mut done = false;
	if MODE & 128 != 0 {
		let first = pair(keys[0], keys[1]) | MASK;
		let pre = keys[..m].partition_point(|&w| w <= first);
		if pre == m {
			done = true;
		} else {
			e = pre / 2;
			leaf = 2 * e;
			for k in 0..e {
				keys[k] = pair(keys[2 * k], keys[2 * k + 1]) | (1 << 9) | (keys[k] & SYM);
			}
		}
	} else {
		keys[0] = pair(keys[0], keys[1]) | (1 << 9) | (keys[0] & SYM);
		e = 1;
		leaf = 2;
	}
	while !done && e < m - 1 {
		if leaf == m || (MODE & 32 != 0 && keys[m - 1] <= keys[inner]) {
			break;
		}
		debug_assert!(inner < e);
		let (x, y);
		if keys[leaf + 1] <= keys[inner] {
			x = keys[leaf];
			y = keys[leaf + 1];
			leaf += 2;
		} else if inner + 1 < e && keys[inner + 1] < keys[leaf] {
			x = keys[inner];
			y = keys[inner + 1];
			inner += 2;
		} else {
			x = keys[leaf];
			y = keys[inner];
			leaf += 1;
			inner += 1;
		}
		debug_assert!(e < leaf);
		keys[e] = pair(x, y) | (((inner + 1) as u64) << 9) | (keys[e] & SYM);
		e += 1;
	}
	let getp = |k: usize| -> usize {
		if k >= e {
			inner.max((2 * k).saturating_sub(m))
		} else if k == 0 {
			0
		} else {
			(((keys[k - 1] >> 9) & SYM) - 1) as usize
		}
	};
	let mut counts = [0u32; 16];
	let mut h = m - 1;
	let mut remaining = m;
	let mut debt = 0u32;
	let lim = max_bits as usize;
	for d in 1..=lim {
		if h == 0 {
			break;
		}
		let lo = getp(h);
		if d == lim {
			counts[d] = remaining as u32;
			debt = (remaining - 2 * (h - lo)) as u32;
			break;
		}
		let t = getp(lo);
		let leaves = 2 * (h - lo) - (lo - t);
		counts[d] = leaves as u32;
		remaining -= leaves;
		h = lo;
	}
	while debt > 0 {
		let mut d = lim - 1;
		while counts[d] == 0 {
			d -= 1;
		}
		assert!(d > 0);
		if MODE & 64 != 0 {
			let price = (1u32 << (lim - d)) - 1;
			let k = counts[d].min(debt / price);
			if k != 0 {
				counts[d] -= k;
				counts[lim] += k;
				debt -= k * price;
				continue;
			}
		}
		counts[d] -= 1;
		counts[d + 1] += 2;
		counts[lim] -= 1;
		debt -= 1;
	}
	let mut i = 0;
	for d in (1..=lim).rev() {
		for &k in &keys[i..i + counts[d] as usize] {
			lens[(k & SYM) as usize] = d as u8;
		}
		i += counts[d] as usize;
	}
	debug_assert_eq!(i, m);
}
pub fn into<const MODE: u8>(freq: &[u32], max_bits: u8, lens: &mut [u8]) {
	if freq.len() <= 19 {
		fill::<21, MODE>(freq, max_bits, lens)
	} else if freq.len() <= 30 {
		fill::<32, MODE>(freq, max_bits, lens)
	} else if freq.len() <= 32 {
		fill::<34, MODE>(freq, max_bits, lens)
	} else if freq.len() <= 286 {
		fill::<288, MODE>(freq, max_bits, lens)
	} else {
		fill::<290, MODE>(freq, max_bits, lens)
	}
}
pub fn lengths<const MODE: u8>(freq: &[u32], max_bits: u8) -> Vec<u8> {
	let mut out = vec![0; freq.len()];
	into::<MODE>(freq, max_bits, &mut out);
	out
}

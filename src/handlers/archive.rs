use std::fs::File;
use std::io::{BufWriter, Seek, Write};

use super::common::{
	get16, get32, get64, put16, put32, put64, read_at, write_all, ChunkTable, Entry, Res, CHUNK,
	COPY_BUF, EXTRA_ID, EXTRA_MAGIC, SLOT_BUF,
};

pub(crate) struct DirectoryReader {
	buf: Vec<u8>,
	off: u64,
	len: usize,
	end: u64,
}

impl DirectoryReader {
	pub(crate) fn new(start: u64, end: u64) -> Self {
		Self {
			buf: vec![0; (end - start).min(64 * 1024) as usize],
			off: start,
			len: 0,
			end,
		}
	}

	// Local headers and file data are read between directory records.
	pub(crate) fn read(&mut self, arc: &mut File, mut off: u64, mut dst: &mut [u8]) -> Res<()> {
		if off > self.end || dst.len() as u64 > self.end - off {
			return Err("central directory truncated".to_string());
		}
		while !dst.is_empty() {
			if off < self.off || off - self.off >= self.len as u64 {
				self.off = off;
				self.len = (self.end - off).min(self.buf.len() as u64) as usize;
				read_at(arc, off, &mut self.buf[..self.len])?;
			}
			let i = (off - self.off) as usize;
			let n = dst.len().min(self.len - i);
			dst[..n].copy_from_slice(&self.buf[i..i + n]);
			off += n as u64;
			dst = &mut dst[n..];
		}
		Ok(())
	}
}

pub(crate) fn make_local_header(
	name: &str,
	method: u16,
	crc: u32,
	comp_size: u64,
	uncomp_size: u64,
	zip64_local: bool,
	use_extra: bool,
	nchunks: u32,
	csizes: &[u32],
) -> Res<Vec<u8>> {
	let fnlen = name.len();
	if fnlen > 65535 {
		return Err("filename too long".to_string());
	}
	let payload = if use_extra {
		12 + 4 * nchunks as usize
	} else {
		0
	};
	let custom = if use_extra { 4 + payload } else { 0 };
	let exlen = if zip64_local { 20 } else { 0 } + custom;
	if exlen > 65535 {
		return Err("extra field too long".to_string());
	}
	let mut h = Vec::with_capacity(30 + fnlen + exlen);
	put32(&mut h, 0x0403_4b50);
	put16(&mut h, if zip64_local { 45 } else { 20 });
	put16(&mut h, 0);
	put16(&mut h, method);
	put16(&mut h, 0);
	put16(&mut h, 0x0021);
	put32(&mut h, crc);
	put32(&mut h, if zip64_local { 0xFFFF_FFFF } else { comp_size as u32 });
	put32(&mut h, if zip64_local { 0xFFFF_FFFF } else { uncomp_size as u32 });
	put16(&mut h, fnlen as u16);
	put16(&mut h, exlen as u16);
	h.extend_from_slice(name.as_bytes());
	if zip64_local {
		put16(&mut h, 0x0001);
		put16(&mut h, 16);
		put64(&mut h, uncomp_size);
		put64(&mut h, comp_size);
	}
	if use_extra {
		put16(&mut h, EXTRA_ID);
		put16(&mut h, payload as u16);
		if method == 8 {
			put32(&mut h, EXTRA_MAGIC);
			put32(&mut h, CHUNK as u32);
			put32(&mut h, nchunks);
			for &c in csizes {
				put32(&mut h, c);
			}
		} else {
			h.resize(h.len() + payload, 0);
		}
	}
	Ok(h)
}

pub(crate) fn make_central_header(e: &Entry) -> Res<Vec<u8>> {
	let fnlen = e.name.len();
	let z_uncomp = e.uncomp_size >= 0xFFFF_FFFF;
	let z_comp = e.comp_size >= 0xFFFF_FFFF;
	let z_off = e.local_off >= 0xFFFF_FFFF;
	let z64 = z_uncomp || z_comp || z_off;
	let mut payload = 0usize;
	if z_uncomp {
		payload += 8;
	}
	if z_comp {
		payload += 8;
	}
	if z_off {
		payload += 8;
	}
	let exlen = if z64 { 4 + payload } else { 0 };
	let mut h = Vec::with_capacity(46 + fnlen + exlen);
	put32(&mut h, 0x0201_4b50);
	let version = if z64 || e.zip64_local { 45u16 } else { 20u16 };
	put16(&mut h, (3 << 8) | version);
	put16(&mut h, version);
	put16(&mut h, 0);
	put16(&mut h, e.method);
	put16(&mut h, 0);
	put16(&mut h, 0x0021);
	put32(&mut h, e.crc);
	put32(&mut h, if z_comp { 0xFFFF_FFFF } else { e.comp_size as u32 });
	put32(&mut h, if z_uncomp { 0xFFFF_FFFF } else { e.uncomp_size as u32 });
	put16(&mut h, fnlen as u16);
	put16(&mut h, exlen as u16);
	put16(&mut h, 0);
	put16(&mut h, 0);
	put16(&mut h, 0);
	put32(&mut h, if e.name.ends_with('/') { (0o040755u32 << 16) | 0x10 } else { 0o100644u32 << 16 });
	put32(&mut h, if z_off { 0xFFFF_FFFF } else { e.local_off as u32 });
	h.extend_from_slice(e.name.as_bytes());
	if z64 {
		put16(&mut h, 0x0001);
		put16(&mut h, payload as u16);
		if z_uncomp {
			put64(&mut h, e.uncomp_size);
		}
		if z_comp {
			put64(&mut h, e.comp_size);
		}
		if z_off {
			put64(&mut h, e.local_off);
		}
	}
	Ok(h)
}

pub(crate) fn finish_archive(out: &mut File, entries: &[Entry]) -> Res<()> {
	let cd_start = out
		.stream_position()
		.map_err(|e| format!("seek: {}", e))?;
	{
		let mut cd = BufWriter::with_capacity(COPY_BUF, &mut *out);
		for e in entries {
			let h = make_central_header(e)?;
			write_all(&mut cd, &h)?;
		}
		cd.flush().map_err(|e| format!("write: {}", e))?;
	}
	let cd_end = out
		.stream_position()
		.map_err(|e| format!("seek: {}", e))?;
	let cd_size = cd_end - cd_start;
	let count = entries.len();
	let need64 = count >= 0xFFFF || cd_size >= 0xFFFF_FFFF || cd_start >= 0xFFFF_FFFF;
	if need64 {
		let zoff = out
			.stream_position()
			.map_err(|e| format!("seek: {}", e))?;
		let mut z = Vec::with_capacity(56);
		put32(&mut z, 0x0606_4b50);
		put64(&mut z, 44);
		put16(&mut z, (3 << 8) | 45);
		put16(&mut z, 45);
		put32(&mut z, 0);
		put32(&mut z, 0);
		put64(&mut z, count as u64);
		put64(&mut z, count as u64);
		put64(&mut z, cd_size);
		put64(&mut z, cd_start);
		write_all(out, &z)?;
		let mut l = Vec::with_capacity(20);
		put32(&mut l, 0x0706_4b50);
		put32(&mut l, 0);
		put64(&mut l, zoff);
		put32(&mut l, 1);
		write_all(out, &l)?;
	}
	let mut e = Vec::with_capacity(22);
	put32(&mut e, 0x0605_4b50);
	put16(&mut e, 0);
	put16(&mut e, 0);
	put16(&mut e, if need64 { 0xFFFF } else { count as u16 });
	put16(&mut e, if need64 { 0xFFFF } else { count as u16 });
	put32(&mut e, if need64 { 0xFFFF_FFFF } else { cd_size as u32 });
	put32(&mut e, if need64 { 0xFFFF_FFFF } else { cd_start as u32 });
	put16(&mut e, 0);
	write_all(out, &e)?;
	Ok(())
}

pub(crate) fn parse_extra(
	ex: &[u8],
	uncomp_size: &mut u64,
	comp_size: &mut u64,
	local_off: &mut u64,
	central: bool,
) -> Option<ChunkTable> {
	let mut table = None;
	let mut p = 0usize;
	while p + 4 <= ex.len() {
		let id = get16(&ex[p..]);
		let len = get16(&ex[p + 2..]) as usize;
		p += 4;
		if p + len > ex.len() {
			break;
		}
		let d = &ex[p..p + len];
		if id == 0x0001 {
			let mut q = 0usize;
			if *uncomp_size == 0xFFFF_FFFF && q + 8 <= len {
				*uncomp_size = get64(&d[q..]);
				q += 8;
			}
			if *comp_size == 0xFFFF_FFFF && q + 8 <= len {
				*comp_size = get64(&d[q..]);
				q += 8;
			}
			if central && *local_off == 0xFFFF_FFFF && q + 8 <= len {
				*local_off = get64(&d[q..]);
			}
		} else if id == EXTRA_ID && len >= 12 && get32(d) == EXTRA_MAGIC {
			let chunk = get32(&d[4..]);
			let n = get32(&d[8..]);
			let fits = (n as usize)
				.checked_mul(4)
				.and_then(|v| v.checked_add(12))
				== Some(len);
			if chunk > 0 && fits {
				let mut sizes = Vec::with_capacity(n as usize);
				for i in 0..n as usize {
					sizes.push(get32(&d[12 + 4 * i..]));
				}
				table = Some(ChunkTable {
					chunk,
					nchunks: n,
					sizes,
				});
			}
		}
		p += len;
	}
	table
}

pub(crate) fn chunk_table_valid(ct: &ChunkTable, uncomp_size: u64, comp_size: u64) -> bool {
	if ct.chunk == 0 || ct.chunk as usize > CHUNK || ct.nchunks == 0 {
		return false;
	}
	let chunks = ct.chunk as u64;
	if uncomp_size.div_ceil(chunks) != ct.nchunks as u64 {
		return false;
	}
	if ct.sizes.len() != ct.nchunks as usize {
		return false;
	}
	let mut sum = 0u64;
	for &s in &ct.sizes {
		if s == 0 || s as usize > SLOT_BUF {
			return false;
		}
		sum = match sum.checked_add(s as u64) {
			Some(v) => v,
			None => return false,
		};
	}
	sum == comp_size
}

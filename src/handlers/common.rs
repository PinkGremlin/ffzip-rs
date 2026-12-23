use std::fs::File;
#[cfg(not(unix))]
use std::io::Read;
use std::io::{Seek, SeekFrom, Write};

pub(crate) const CHUNK: usize = 1 << 20;
pub(crate) const SLOT_BUF: usize = CHUNK + CHUNK / 8 + 4096 + 64;
pub(crate) const COPY_BUF: usize = 1 << 17;
pub(crate) const EXTRA_ID: u16 = 0xCAFE;
pub(crate) const EXTRA_MAGIC: u32 = 0x5A465A31;
pub(crate) const ZIP64_LIMIT: u64 = 0xFF00_0000;

pub(crate) type Res<T> = Result<T, String>;

pub(crate) struct Entry {
	pub(crate) name: String,
	pub(crate) local_off: u64,
	pub(crate) comp_size: u64,
	pub(crate) uncomp_size: u64,
	pub(crate) crc: u32,
	pub(crate) method: u16,
	pub(crate) zip64_local: bool,
}

pub(crate) struct ChunkTable {
	pub(crate) chunk: u32,
	pub(crate) nchunks: u32,
	pub(crate) sizes: Vec<u32>,
}

pub(crate) fn put16(out: &mut Vec<u8>, v: u16) {
	out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn put32(out: &mut Vec<u8>, v: u32) {
	out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn put64(out: &mut Vec<u8>, v: u64) {
	out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn get16(b: &[u8]) -> u16 {
	u16::from_le_bytes([b[0], b[1]])
}

pub(crate) fn get32(b: &[u8]) -> u32 {
	u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

pub(crate) fn get64(b: &[u8]) -> u64 {
	u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

pub(crate) fn write_all(f: &mut impl Write, buf: &[u8]) -> Res<()> {
	f.write_all(buf).map_err(|e| format!("write: {}", e))
}

pub(crate) fn read_at(f: &mut File, off: u64, buf: &mut [u8]) -> Res<()> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::FileExt;
		f.read_exact_at(buf, off).map_err(|e| format!("read: {}", e))
	}
	#[cfg(not(unix))]
	{
		f.seek(SeekFrom::Start(off))
			.map_err(|e| format!("seek: {}", e))?;
		f.read_exact(buf).map_err(|e| format!("read: {}", e))
	}
}

pub(crate) fn file_size(f: &mut File) -> Res<u64> {
	let meta = f.metadata().map_err(|e| format!("stat: {}", e))?;
	if meta.is_file() {
		return Ok(meta.len());
	}
	let pos = f.stream_position().map_err(|e| format!("seek: {}", e))?;
	let sz = f.seek(SeekFrom::End(0)).map_err(|e| format!("seek: {}", e))?;
	f.seek(SeekFrom::Start(pos))
		.map_err(|e| format!("seek: {}", e))?;
	Ok(sz)
}

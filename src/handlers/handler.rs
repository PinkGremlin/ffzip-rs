use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use crc32fast::Hasher;
use flate2::{Decompress, FlushDecompress, Status};

use super::archive::{chunk_table_valid, finish_archive, make_local_header, parse_extra};
use super::common::{
	file_size, get16, get32, get64, read_at, write_all, ChunkTable, Entry, Res, CHUNK, COPY_BUF,
	SLOT_BUF, ZIP64_LIMIT,
};
use super::workers::{Job, JobResult, WorkerPool};

fn normalize_arcname(name: &str) -> Res<String> {
	let mut slashy: String = name
		.chars()
		.map(|c| if c == '\\' { '/' } else { c })
		.collect();
	while slashy.starts_with('/') {
		slashy.remove(0);
	}
	while slashy.starts_with("./") {
		slashy.drain(..2);
	}
	if slashy.is_empty() {
		return Err(format!("bad filename {}", name));
	}
	Ok(slashy)
}

fn compress_entry(
	pool: &WorkerPool,
	fdin: &mut File,
	fdout: &mut File,
	name: &str,
	e: &mut Entry,
) -> Res<()> {
	let size = file_size(fdin)?;
	let hdr_off = fdout
		.stream_position()
		.map_err(|e| format!("seek: {}", e))?;
	let arcname = normalize_arcname(name)?;
	if size == 0 {
		*e = Entry {
			name: arcname.clone(),
			local_off: hdr_off,
			comp_size: 0,
			uncomp_size: 0,
			crc: 0,
			method: 0,
			zip64_local: false,
		};
		let h = make_local_header(&arcname, 0, 0, 0, 0, false, false, 0, &[])?;
		write_all(fdout, &h)?;
		return Ok(());
	}
	let uncomp_size = size;
	let nchunks64 = (uncomp_size + CHUNK as u64 - 1) / CHUNK as u64;
	if nchunks64 > u32::MAX as u64 {
		return Err("file too large".to_string());
	}
	let use_extra = nchunks64 <= ((65535usize - 4 - 12) / 4) as u64;
	let nchunks = nchunks64 as u32;
	let zip64_local = uncomp_size >= ZIP64_LIMIT;
	let mut csizes = if use_extra {
		vec![0u32; nchunks as usize]
	} else {
		Vec::new()
	};
	let extra_n = if use_extra { nchunks } else { 0 };
	let h = make_local_header(
		&arcname,
		8,
		0,
		0,
		0,
		zip64_local,
		use_extra,
		extra_n,
		&csizes,
	)?;
	write_all(fdout, &h)?;
	let data_start = fdout
		.stream_position()
		.map_err(|e| format!("seek: {}", e))?;
	let mut crc_acc = Hasher::new();
	let mut next_in = 0u64;
	let mut next_out = 0u64;
	let mut total_out = 0u64;
	let mut pending: BTreeMap<u32, JobResult> = BTreeMap::new();
	while next_out < nchunks64 {
		while next_in < nchunks64 && next_in - next_out < pool.max_inflight as u64 {
			let off = next_in * CHUNK as u64;
			let left = size - off;
			let len = left.min(CHUNK as u64) as usize;
			let mut buf = vec![0u8; len];
			read_at(fdin, off, &mut buf)?;
			pool.submit(Job {
				idx: next_in as u32,
				last: next_in == nchunks64 - 1,
				inflate: false,
				input: buf,
			});
			next_in += 1;
		}
		let res = pool.recv();
		if let Some(err) = res.err {
			return Err(err);
		}
		pending.insert(res.idx, res);
		while let Some(r) = pending.remove(&(next_out as u32)) {
						crc_acc.combine(&Hasher::new_with_initial_len(r.crc, (size - next_out * CHUNK as u64).min(CHUNK as u64)));
			if use_extra {
				if r.output.len() > u32::MAX as usize {
					return Err("chunk too large".to_string());
				}
				csizes[next_out as usize] = r.output.len() as u32;
			}
			write_all(fdout, &r.output)?;
			total_out += r.output.len() as u64;
			next_out += 1;
		}
	}
	let crc = crc_acc.finalize();
	let mut method = 8u16;
	let mut comp_size = total_out;
	if total_out >= uncomp_size {
		method = 0;
		comp_size = uncomp_size;
		fdout.seek(SeekFrom::Start(data_start))
			.map_err(|e| format!("seek: {}", e))?;
		fdin.seek(SeekFrom::Start(0))
			.map_err(|e| format!("seek: {}", e))?;
		let mut buf = vec![0u8; CHUNK];
		let mut left = uncomp_size;
		while left > 0 {
			let n = left.min(CHUNK as u64) as usize;
			fdin.read_exact(&mut buf[..n])
				.map_err(|e| format!("read {}: {}", name, e))?;
			write_all(fdout, &buf[..n])?;
			left -= n as u64;
		}
		fdout.set_len(data_start + uncomp_size)
			.map_err(|e| format!("truncate: {}", e))?;
		fdout.seek(SeekFrom::Start(data_start + uncomp_size))
			.map_err(|e| format!("seek: {}", e))?;
	}
	fdout.seek(SeekFrom::Start(hdr_off))
		.map_err(|e| format!("seek: {}", e))?;
	let h = make_local_header(
		&arcname,
		method,
		crc,
		comp_size,
		uncomp_size,
		zip64_local,
		use_extra,
		extra_n,
		&csizes,
	)?;
	write_all(fdout, &h)?;
	fdout.seek(SeekFrom::End(0))
		.map_err(|e| format!("seek: {}", e))?;
	*e = Entry {
		name: arcname,
		local_off: hdr_off,
		comp_size,
		uncomp_size,
		crc,
		method,
		zip64_local,
	};
	Ok(())
}

fn compress_small_run(
	pool: &WorkerPool,
	files: &[String],
	out: &mut File,
	entries: &mut Vec<Entry>,
) -> Res<()> {
	let count = files.len();
	let mut sizes = vec![0u64; count];
	let mut next_in = 0usize;
	let mut next_out = 0usize;
	let mut pending: BTreeMap<u32, JobResult> = BTreeMap::new();
	while next_out < count {
		while next_in < count && next_in - next_out < pool.max_inflight {
			let path = &files[next_in];
			let mut input = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
			let size = file_size(&mut input)?;
			if size == 0 || size > CHUNK as u64 {
				return Err("small batch size changed".to_string());
			}
			let mut buf = vec![0u8; size as usize];
			input
				.read_exact(&mut buf)
				.map_err(|e| format!("read {}: {}", path, e))?;
			sizes[next_in] = size;
			pool.submit(Job {
				idx: next_in as u32,
				last: true,
				inflate: false,
				input: buf,
			});
			next_in += 1;
		}
		let res = pool.recv();
		if let Some(err) = res.err {
			return Err(err);
		}
		pending.insert(res.idx, res);
		while let Some(r) = pending.remove(&(next_out as u32)) {
			let path = &files[next_out];
			let size = sizes[next_out];
			let name = normalize_arcname(path)?;
			let local_off = out
				.stream_position()
				.map_err(|e| format!("seek: {}", e))?;
			let comp_len = r.output.len() as u64;
			if comp_len >= size {
				let h = make_local_header(&name, 0, r.crc, size, size, false, false, 0, &[])?;
				write_all(out, &h)?;
				let mut input = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
				let mut buf = vec![0u8; size as usize];
				input
					.read_exact(&mut buf)
					.map_err(|e| format!("read {}: {}", path, e))?;
				write_all(out, &buf)?;
				entries.push(Entry {
					name,
					local_off,
					comp_size: size,
					uncomp_size: size,
					crc: r.crc,
					method: 0,
					zip64_local: false,
				});
			} else {
				let csizes = [comp_len as u32];
				let h = make_local_header(
					&name,
					8,
					r.crc,
					comp_len,
					size,
					false,
					true,
					1,
					&csizes,
				)?;
				write_all(out, &h)?;
				write_all(out, &r.output)?;
				entries.push(Entry {
					name,
					local_off,
					comp_size: comp_len,
					uncomp_size: size,
					crc: r.crc,
					method: 8,
					zip64_local: false,
				});
			}
			next_out += 1;
		}
	}
	Ok(())
}

fn out_path(outdir: &str, name: &str) -> Res<PathBuf> {
	let p = Path::new(name);
	if p.is_absolute() || name.starts_with('/') || name.starts_with('\\') {
		return Err(format!("unsafe path {}", name));
	}
	let mut rel = PathBuf::new();
	for comp in p.components() {
		match comp {
			Component::Normal(c) => rel.push(c),
			Component::CurDir => {}
			Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
				return Err(format!("unsafe path {}", name));
			}
		}
	}
	if rel.as_os_str().is_empty() {
		return Err("bad entry name".to_string());
	}
	Ok(Path::new(outdir).join(rel))
}

fn extract_chunked(
	pool: &WorkerPool,
	arc: &mut File,
	out: &mut File,
	data_off: u64,
	uncomp_size: u64,
	want_crc: u32,
	ct: &ChunkTable,
) -> Res<()> {
	let chunk = ct.chunk as u64;
	let n = ct.nchunks as u64;
	let mut read_off = data_off;
	let mut next_in = 0u64;
	let mut next_out = 0u64;
	let mut total = 0u64;
	let mut crc_acc = Hasher::new();
	let mut pending: BTreeMap<u32, JobResult> = BTreeMap::new();
	while next_out < n {
		while next_in < n && next_in - next_out < pool.max_inflight as u64 {
			let clen = ct.sizes[next_in as usize] as usize;
			let mut buf = vec![0u8; clen];
			read_at(arc, read_off, &mut buf)?;
			read_off += clen as u64;
			pool.submit(Job {
				idx: next_in as u32,
				last: next_in == n - 1,
				inflate: true,
				input: buf,
			});
			next_in += 1;
		}
		let res = pool.recv();
		if let Some(err) = res.err {
			return Err(err);
		}
		pending.insert(res.idx, res);
		while let Some(r) = pending.remove(&(next_out as u32)) {
			let remain = uncomp_size - next_out * chunk;
			let expect = remain.min(chunk) as usize;
			if r.output.len() != expect {
				return Err("inflated size mismatch".to_string());
			}
			crc_acc.combine(&Hasher::new_with_initial_len(r.crc, r.output.len() as u64));
			write_all(out, &r.output)?;
			total += r.output.len() as u64;
			next_out += 1;
		}
	}
	if total != uncomp_size || crc_acc.finalize() != want_crc {
		return Err("crc/size mismatch".to_string());
	}
	Ok(())
}

fn extract_serial(
	arc: &mut File,
	out: &mut File,
	data_off: u64,
	method: u16,
	comp_size: u64,
	uncomp_size: u64,
	want_crc: u32,
) -> Res<()> {
	let mut hasher = Hasher::new();
	let mut total = 0u64;
	if method == 0 {
		if comp_size != uncomp_size {
			return Err("store size mismatch".to_string());
		}
		let mut buf = vec![0u8; COPY_BUF];
		let mut off = 0u64;
		while off < comp_size {
			let n = (comp_size - off).min(COPY_BUF as u64) as usize;
			read_at(arc, data_off + off, &mut buf[..n])?;
			hasher.update(&buf[..n]);
			write_all(out, &buf[..n])?;
			off += n as u64;
			total += n as u64;
		}
	} else if method == 8 {
		let mut z = Decompress::new(false);
		let mut inbuf = vec![0u8; COPY_BUF];
		let mut outbuf = vec![0u8; COPY_BUF];
		let mut file_off = data_off;
		let mut left = comp_size;
		let mut in_len = 0usize;
		let mut in_pos = 0usize;
		loop {
			if in_pos == in_len && left > 0 {
				let n = left.min(COPY_BUF as u64) as usize;
				read_at(arc, file_off, &mut inbuf[..n])?;
				file_off += n as u64;
				left -= n as u64;
				in_len = n;
				in_pos = 0;
			}
			let before_in = z.total_in();
			let before_out = z.total_out();
			let status = z
				.decompress(&inbuf[in_pos..in_len], &mut outbuf, FlushDecompress::None)
				.map_err(|e| format!("inflate failed: {}", e))?;
			let din = (z.total_in() - before_in) as usize;
			let dout = (z.total_out() - before_out) as usize;
			in_pos += din;
			if dout > 0 {
				hasher.update(&outbuf[..dout]);
				write_all(out, &outbuf[..dout])?;
				total += dout as u64;
			}
			if status == Status::StreamEnd {
				break;
			}
			if din == 0 && dout == 0 {
				if in_pos == in_len && left == 0 {
					return Err("truncated deflate stream".to_string());
				}
				if in_pos < in_len {
					return Err("inflate stalled".to_string());
				}
			}
		}
		if z.total_in() != comp_size {
			return Err("trailing compressed data".to_string());
		}
	} else {
		return Err(format!("unsupported method {}", method));
	}
	if total != uncomp_size || hasher.finalize() != want_crc {
		return Err("crc/size mismatch".to_string());
	}
	Ok(())
}

struct PendingSmall {
	idx: u32,
	path: PathBuf,
	uncomp_size: u64,
	want_crc: u32,
}

fn drain_small_extract(pool: &WorkerPool, pending: &mut Vec<PendingSmall>) -> Res<()> {
	if pending.is_empty() {
		return Ok(());
	}
	let mut results: BTreeMap<u32, JobResult> = BTreeMap::new();
	while results.len() < pending.len() {
		let res = pool.recv();
		if let Some(err) = res.err {
			return Err(err);
		}
		results.insert(res.idx, res);
	}
	for item in pending.drain(..) {
		let r = results
			.remove(&item.idx)
			.ok_or_else(|| "missing job result".to_string())?;
		if r.output.len() as u64 != item.uncomp_size {
			return Err("inflated size mismatch".to_string());
		}
		if r.crc != item.want_crc {
			return Err("crc/size mismatch".to_string());
		}
		if let Some(parent) = item.path.parent() {
			if !parent.as_os_str().is_empty() {
				fs::create_dir_all(parent)
					.map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
			}
		}
		let mut out = File::create(&item.path)
			.map_err(|e| format!("create {}: {}", item.path.display(), e))?;
		write_all(&mut out, &r.output)?;
	}
	Ok(())
}

fn extract_archive(archive: &str, outdir: &str, nthreads: usize) -> Res<()> {
	let mut arc = File::open(archive).map_err(|e| format!("open {}: {}", archive, e))?;
	let fsize = file_size(&mut arc)?;
	if fsize < 22 {
		return Err("not a zip".to_string());
	}
	let tail_len = fsize.min(65557) as usize;
	let mut buf = vec![0u8; tail_len];
	read_at(&mut arc, fsize - tail_len as u64, &mut buf)?;
	let mut eocd_rel: Option<usize> = None;
	if tail_len >= 22 {
		for i in (0..=tail_len - 22).rev() {
			if get32(&buf[i..]) == 0x0605_4b50 {
				let clen = get16(&buf[i + 20..]) as usize;
				if i + 22 + clen == tail_len {
					eocd_rel = Some(i);
					break;
				}
			}
		}
	}
	let eocd_rel = eocd_rel.ok_or_else(|| "eocd not found".to_string())?;
	let eocd_off = fsize - tail_len as u64 + eocd_rel as u64;
	let count16 = get16(&buf[eocd_rel + 10..]);
	let cd_size32 = get32(&buf[eocd_rel + 12..]);
	let cd_off32 = get32(&buf[eocd_rel + 16..]);
	let mut count = count16 as u64;
	let mut cd_off = cd_off32 as u64;
	let need64 = count16 == 0xFFFF || cd_size32 == 0xFFFF_FFFF || cd_off32 == 0xFFFF_FFFF;
	if eocd_off >= 20 {
		let mut loc = [0u8; 20];
		read_at(&mut arc, eocd_off - 20, &mut loc)?;
		if get32(&loc) == 0x0706_4b50 {
			let zoff = get64(&loc[8..]);
			let mut z = [0u8; 56];
			read_at(&mut arc, zoff, &mut z)?;
			if get32(&z) != 0x0606_4b50 {
				return Err("bad zip64 eocd".to_string());
			}
			count = get64(&z[32..]);
			cd_off = get64(&z[48..]);
		} else if need64 {
			return Err("zip64 locator missing".to_string());
		}
	} else if need64 {
		return Err("zip64 locator missing".to_string());
	}
	drop(buf);
	let pool = WorkerPool::new(nthreads);
	let mut pending_small: Vec<PendingSmall> = Vec::new();
	let mut cd_pos = cd_off;
	for _ in 0..count {
		let mut ch = [0u8; 46];
		read_at(&mut arc, cd_pos, &mut ch)?;
		if get32(&ch) != 0x0201_4b50 {
			return Err("bad central directory".to_string());
		}
		let method = get16(&ch[10..]);
		let want_crc = get32(&ch[16..]);
		let mut comp_size = get32(&ch[20..]) as u64;
		let mut uncomp_size = get32(&ch[24..]) as u64;
		let fnlen = get16(&ch[28..]) as usize;
		let exlen = get16(&ch[30..]) as usize;
		let comlen = get16(&ch[32..]) as usize;
		let mut local_off = get32(&ch[42..]) as u64;
		let mut name_bytes = vec![0u8; fnlen];
		read_at(&mut arc, cd_pos + 46, &mut name_bytes)?;
		let name = String::from_utf8_lossy(&name_bytes).into_owned();
		let mut ex = vec![0u8; exlen];
		if exlen > 0 {
			read_at(&mut arc, cd_pos + 46 + fnlen as u64, &mut ex)?;
		}
		parse_extra(&ex, &mut uncomp_size, &mut comp_size, &mut local_off, true);
		cd_pos += 46 + fnlen as u64 + exlen as u64 + comlen as u64;
		if name.ends_with('/') {
			continue;
		}
		let path = out_path(outdir, &name)?;
		let mut lh = [0u8; 30];
		read_at(&mut arc, local_off, &mut lh)?;
		if get32(&lh) != 0x0403_4b50 {
			return Err("bad local header".to_string());
		}
		let lfn = get16(&lh[26..]) as u64;
		let lex = get16(&lh[28..]) as u64;
		let mut lusize = get32(&lh[22..]) as u64;
		let mut lcsize = get32(&lh[18..]) as u64;
		let mut lexb = vec![0u8; lex as usize];
		if lex > 0 {
			read_at(&mut arc, local_off + 30 + lfn, &mut lexb)?;
		}
		let mut unused_off = 0u64;
		let ct = parse_extra(&lexb, &mut lusize, &mut lcsize, &mut unused_off, false);
		let data_off = local_off + 30 + lfn + lex;
		if method == 8
			&& uncomp_size > 0
			&& uncomp_size <= CHUNK as u64
			&& comp_size > 0
			&& comp_size <= SLOT_BUF as u64
		{
			let idx = pending_small.len() as u32;
			let mut cbuf = vec![0u8; comp_size as usize];
			read_at(&mut arc, data_off, &mut cbuf)?;
			pool.submit(Job {
				idx,
				last: true,
				inflate: true,
				input: cbuf,
			});
			pending_small.push(PendingSmall {
				idx,
				path,
				uncomp_size,
				want_crc,
			});
			if pending_small.len() >= pool.max_inflight {
				drain_small_extract(&pool, &mut pending_small)?;
			}
			continue;
		}
		drain_small_extract(&pool, &mut pending_small)?;
		if let Some(parent) = path.parent() {
			if !parent.as_os_str().is_empty() {
				fs::create_dir_all(parent)
					.map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
			}
		}
		let mut out = File::create(&path)
			.map_err(|e| format!("create {}: {}", path.display(), e))?;
		let mut done = false;
		if let Some(ref table) = ct {
			if chunk_table_valid(table, uncomp_size, comp_size) {
				extract_chunked(
					&pool,
					&mut arc,
					&mut out,
					data_off,
					uncomp_size,
					want_crc,
					table,
				)?;
				done = true;
			}
		}
		if !done {
			extract_serial(
				&mut arc,
				&mut out,
				data_off,
				method,
				comp_size,
				uncomp_size,
				want_crc,
			)?;
		}
	}
	drain_small_extract(&pool, &mut pending_small)?;
	drop(pool);
	Ok(())
}

pub fn handle_compress(archive: &str, files: &[String], nthreads: usize) -> Res<()> {
	let mut out = File::create(archive).map_err(|e| format!("create {}: {}", archive, e))?;
	let pool = WorkerPool::new(nthreads);
	let mut entries = Vec::with_capacity(files.len());
	let mut i = 0usize;
	while i < files.len() {
		let mut input =
			File::open(&files[i]).map_err(|e| format!("open {}: {}", files[i], e))?;
		let size = file_size(&mut input)?;
		if size > 0 && size <= CHUNK as u64 {
			let start = i;
			let mut end = i + 1;
			while end < files.len() {
				let mut f =
					File::open(&files[end]).map_err(|e| format!("open {}: {}", files[end], e))?;
				let sz = file_size(&mut f)?;
				if sz == 0 || sz > CHUNK as u64 {
					break;
				}
				end += 1;
			}
			if end - start >= 2 {
				compress_small_run(&pool, &files[start..end], &mut out, &mut entries)?;
				i = end;
				continue;
			}
		}
		let mut entry = Entry {
			name: String::new(),
			local_off: 0,
			comp_size: 0,
			uncomp_size: 0,
			crc: 0,
			method: 0,
			zip64_local: false,
		};
		compress_entry(&pool, &mut input, &mut out, &files[i], &mut entry)?;
		entries.push(entry);
		i += 1;
	}
	finish_archive(&mut out, &entries)?;
	Ok(())
}

pub fn handle_extract(archive: &str, outdir: &str, nthreads: usize) -> Res<()> {
	extract_archive(archive, outdir, nthreads)
}

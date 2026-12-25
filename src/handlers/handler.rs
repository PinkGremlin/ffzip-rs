use std::fs::{self, File};
use std::io::{BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use crc32fast::Hasher;
use flate2::{Decompress, FlushDecompress, Status};

use crate::codec::Encoder;

use super::archive::{
	chunk_table_valid, finish_archive, make_local_header, parse_extra, DirectoryReader,
};
use super::common::{
	file_size, get16, get32, get64, read_at, write_all, ChunkTable, Entry, Res, CHUNK, COPY_BUF,
	SLOT_BUF, ZIP64_LIMIT,
};
use super::workers::{Job, ReorderBuffer, WorkerPool};

const SERIAL_SMALL_RUN: u64 = 256 * 1024;
const PARALLEL_INPUT_LIMIT: u64 = 32 * 1024 * 1024;
const PARALLEL_MAX_WORKERS: usize = 32;

struct SmallResult {
	name: String,
	size: u64,
	crc: u32,
	method: u16,
	payload: Vec<u8>,
}

fn compress_small_parallel(
	inputs: &[Input],
	file_indices: &[(usize, u64)],
	out: &mut File,
	entries: &mut Vec<Entry>,
	nthreads: usize,
	level: u32,
) -> Res<()> {
	let count = file_indices.len();
	let workers = nthreads.min(count).min(PARALLEL_MAX_WORKERS).max(1);
	let mut slots: Vec<Option<SmallResult>> = Vec::with_capacity(count);
	slots.resize_with(count, || None);
	std::thread::scope(|scope| {
		let mut handles = Vec::with_capacity(workers);
		for w in 0..workers {
			handles.push(scope.spawn(move || -> Res<Vec<(usize, SmallResult)>> {
				let mut encoder = Encoder::new();
				let mut input = Vec::new();
				let mut out = Vec::with_capacity(count / workers + 1);
				let mut k = w;
				while k < count {
					let (input_idx, expected) = file_indices[k];
					let Input::File(path) = &inputs[input_idx] else {
						unreachable!();
					};
					let mut file = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
					let size = file_size(&mut file)?;
					if size > CHUNK as u64 || (size == 0 && expected != 0) {
						return Err("small batch size changed".to_string());
					}
					let name = normalize_arcname(path)?;
					if size == 0 {
						out.push((k, SmallResult { name, size, crc: 0, method: 0, payload: Vec::new() }));
						k += workers;
						continue;
					}
					input.clear();
					input.resize(size as usize, 0);
					file.read_exact(&mut input)
						.map_err(|e| format!("read {}: {}", path, e))?;
					let crc = crc32fast::hash(&input);
					let encoded = encoder.encode(&input, true, level);
					let (method, payload) = if encoded.len() as u64 >= size {
						(0u16, input.clone())
					} else {
						(8u16, encoded)
					};
					out.push((k, SmallResult { name, size, crc, method, payload }));
					k += workers;
				}
				Ok(out)
			}));
		}
		for h in handles {
			let res = h.join().map_err(|_| "compression worker panicked".to_string())??;
			for (k, r) in res {
				slots[k] = Some(r);
			}
		}
		Ok::<(), String>(())
	})?;
	let mut local_off = out.stream_position().map_err(|e| format!("seek: {}", e))?;
	let mut packet = Vec::new();
	let mut results = slots.into_iter().map(|r| r.unwrap());
	for input in inputs {
		match input {
			Input::Dir(arc) => {
				let h = make_local_header(arc, 0, 0, 0, 0, false, false, 0, &[])?;
				write_all(out, &h)?;
				entries.push(Entry {
					name: arc.clone(),
					local_off,
					comp_size: 0,
					uncomp_size: 0,
					crc: 0,
					method: 0,
					zip64_local: false,
				});
				local_off += h.len() as u64;
			}
			Input::File(..) => {
				let r = results.next().unwrap();
				let comp_size = r.payload.len() as u64;
				let h = make_local_header(&r.name, r.method, r.crc, comp_size, r.size, false, false, 0, &[])?;
				packet.clear();
				packet.extend_from_slice(&h);
				packet.extend_from_slice(&r.payload);
				write_all(out, &packet)?;
				entries.push(Entry {
					name: r.name,
					local_off,
					comp_size,
					uncomp_size: r.size,
					crc: r.crc,
					method: r.method,
					zip64_local: false,
				});
				local_off += h.len() as u64 + comp_size;
			}
		}
	}
	finish_archive(out, entries)?;
	Ok(())
}

fn normalize_arcname(name: &str) -> Res<String> {
	let path = Path::new(name);
	if !name.is_empty()
		&& !name.as_bytes().contains(&b'\\')
		&& !name.starts_with('/')
		&& !name.starts_with("./")
		&& !name.split('/').any(|part| part == "..")
	{
		return Ok(name.to_string());
	}
	let mut parts = path.components();
	let name = if matches!(parts.next(), Some(Component::Prefix(_))) && path.is_absolute() {
		parts.as_path().to_str().unwrap_or(name)
	} else {
		name
	};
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
	if slashy.is_empty() || slashy.split('/').any(|part| part == "..") {
		return Err(format!("unsafe filename {}", name));
	}
	Ok(slashy)
}

fn out_path(outdir: &Path, name: &str) -> Res<PathBuf> {
	let slashy = name.replace('\\', "/");
	let p = Path::new(&slashy);
	if p.is_absolute() || slashy.starts_with('/') {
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
	Ok(outdir.join(rel))
}

fn ensure_dir(root: &Path, dir: &Path) -> Res<()> {
	let rel = dir
		.strip_prefix(root)
		.map_err(|_| format!("path escapes output dir: {}", dir.display()))?;
	let mut cur = root.to_path_buf();
	for comp in rel.components() {
		let Component::Normal(c) = comp else {
			return Err(format!("bad output path {}", dir.display()));
		};
		cur.push(c);
		match fs::symlink_metadata(&cur) {
			Ok(m) if m.file_type().is_symlink() => {
				return Err(format!("refusing symlink {}", cur.display()));
			}
			Ok(m) if !m.is_dir() => {
				return Err(format!("not a directory: {}", cur.display()));
			}
			Ok(_) => {}
			Err(e) if e.kind() == ErrorKind::NotFound => match fs::create_dir(&cur) {
				Ok(()) => {}
				Err(e) if e.kind() == ErrorKind::AlreadyExists => {
					let m = fs::symlink_metadata(&cur)
						.map_err(|e| format!("stat {}: {}", cur.display(), e))?;
					if m.file_type().is_symlink() || !m.is_dir() {
						return Err(format!("unsafe directory {}", cur.display()));
					}
				}
				Err(e) => return Err(format!("mkdir {}: {}", cur.display(), e)),
			},
			Err(e) => return Err(format!("stat {}: {}", cur.display(), e)),
		}
	}
	let canon =
		fs::canonicalize(dir).map_err(|e| format!("resolve {}: {}", dir.display(), e))?;
	if !canon.starts_with(root) {
		return Err(format!("path escapes output dir: {}", dir.display()));
	}
	Ok(())
}

fn write_out(root: &Path, path: &Path, write: impl FnOnce(&mut File) -> Res<()>) -> Res<()> {
	let parent = path
		.parent()
		.ok_or_else(|| format!("bad output path {}", path.display()))?;
	ensure_dir(root, parent)?;
	match fs::symlink_metadata(path) {
		Ok(m) => {
			if m.file_type().is_symlink() {
				return Err(format!("refusing symlink {}", path.display()));
			}
			if !m.is_file() {
				return Err(format!("not a regular file: {}", path.display()));
			}
		}
		Err(e) if e.kind() == ErrorKind::NotFound => {}
		Err(e) => return Err(format!("stat {}: {}", path.display(), e)),
	}

	// Stage beside the destination so a failed write or CRC check leaves it alone.
	let mut builder = tempfile::Builder::new();
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		builder.permissions(fs::Permissions::from_mode(0o666));
	}
	let mut tmp = builder
		.tempfile_in(parent)
		.map_err(|e| format!("create temporary file in {}: {}", parent.display(), e))?;
	write(tmp.as_file_mut())?;
	tmp.persist(path)
		.map_err(|e| format!("replace {}: {}", path.display(), e.error))?;
	Ok(())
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
	let use_extra = nchunks64 > 1 && nchunks64 <= ((65535usize - 4 - 12) / 4) as u64;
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
	let mut pending = ReorderBuffer::new(pool.max_inflight);
	while next_out < nchunks64 {
		while next_in < nchunks64 && next_in - next_out < pool.max_inflight as u64 {
			let off = next_in * CHUNK as u64;
			let left = size - off;
			let len = left.min(CHUNK as u64) as usize;
			let mut buf = pool.input_buffer(len);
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
		pending.put(res);
		while let Some(r) = pending.take(next_out as u32) {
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

fn compress_small_serial(
	encoder: &mut Encoder,
	files: &[Input],
	mut out: &mut File,
	entries: &mut Vec<Entry>,
	level: u32,
	mut input: &mut Vec<u8>,
	packet: &mut Vec<u8>,
) -> Res<()> {
	let mut local_off = out.stream_position().map_err(|e| format!("seek: {}", e))?;
	for item in files {
		let Input::File(path) = item else {
			unreachable!();
		};
		let mut file = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
		let size = file_size(&mut file)?;
		if size == 0 || size > CHUNK as u64 {
			return Err("small batch size changed".to_string());
		}
		input.clear();
		input.resize(size as usize, 0);
		file.read_exact(&mut input)
			.map_err(|e| format!("read {}: {}", path, e))?;
		let crc = crc32fast::hash(&input);
		let encoded = encoder.encode(&input, true, level);
		let (method, payload) = if encoded.len() as u64 >= size {
			(0u16, input.as_slice())
		} else {
			(8u16, encoded.as_slice())
		};
		let comp_size = payload.len() as u64;
		let name = normalize_arcname(path)?;
		let h = make_local_header(&name, method, crc, comp_size, size, false, false, 0, &[])?;
		packet.clear();
		packet.extend_from_slice(&h);
		packet.extend_from_slice(payload);
		write_all(&mut out, packet)?;
		entries.push(Entry {
			name,
			local_off,
			comp_size,
			uncomp_size: size,
			crc,
			method,
			zip64_local: false,
		});
		local_off += h.len() as u64 + comp_size;
	}
	Ok(())
}

fn compress_small_run(
	pool: &WorkerPool,
	files: &[Input],
	out: &mut File,
	entries: &mut Vec<Entry>,
) -> Res<()> {
	let mut local_off = out.stream_position().map_err(|e| format!("seek: {}", e))?;
	let mut out = BufWriter::with_capacity(COPY_BUF, out);
	let mut stored = Vec::new();
	let count = files.len();
	let mut sizes = vec![0u64; count];
	let mut next_in = 0usize;
	let mut next_out = 0usize;
	let mut pending = ReorderBuffer::new(pool.max_inflight);
	while next_out < count {
		while next_in < count && next_in - next_out < pool.max_inflight {
			let Input::File(path) = &files[next_in] else {
				unreachable!();
			};
			let mut input = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
			let size = file_size(&mut input)?;
			if size == 0 || size > CHUNK as u64 {
				return Err("small batch size changed".to_string());
			}
			let mut buf = pool.input_buffer(size as usize);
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
		pending.put(res);
		while let Some(r) = pending.take(next_out as u32) {
			let Input::File(path) = &files[next_out] else {
				unreachable!();
			};
			let size = sizes[next_out];
			let name = normalize_arcname(path)?;
			let (method, payload) = if r.output.len() as u64 >= size {
				let mut input = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
				stored.resize(size as usize, 0);
				input.read_exact(&mut stored)
					.map_err(|e| format!("read {}: {}", path, e))?;
				(0, stored.as_slice())
			} else {
				(8, r.output.as_slice())
			};
			let comp_size = payload.len() as u64;
			let h = make_local_header(&name, method, r.crc, comp_size, size, false, false, 0, &[])?;
			write_all(&mut out, &h)?;
			write_all(&mut out, payload)?;
			entries.push(Entry {
				name,
				local_off,
				comp_size,
				uncomp_size: size,
				crc: r.crc,
				method,
				zip64_local: false,
			});
			local_off += h.len() as u64 + comp_size;
			next_out += 1;
		}
	}
	out.flush().map_err(|e| format!("write: {}", e))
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
	let mut pending = ReorderBuffer::new(pool.max_inflight);
	while next_out < n {
		while next_in < n && next_in - next_out < pool.max_inflight as u64 {
			let clen = ct.sizes[next_in as usize] as usize;
			let mut buf = pool.input_buffer(clen);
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
		pending.put(res);
		while let Some(r) = pending.take(next_out as u32) {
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
				if dout as u64 > uncomp_size - total {
					return Err("inflated size mismatch".to_string());
				}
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

fn drain_small_extract(pool: &WorkerPool, root: &Path, pending: &mut Vec<PendingSmall>) -> Res<()> {
	if pending.is_empty() {
		return Ok(());
	}
	let mut results = ReorderBuffer::new(pending.len());
	for _ in 0..pending.len() {
		let res = pool.recv();
		if let Some(err) = res.err {
			return Err(err);
		}
		results.put(res);
	}
	for item in pending.drain(..) {
		let r = results
			.take(item.idx)
			.ok_or_else(|| "missing job result".to_string())?;
		if r.output.len() as u64 != item.uncomp_size {
			return Err("inflated size mismatch".to_string());
		}
		if r.crc != item.want_crc {
			return Err("crc/size mismatch".to_string());
		}
		write_out(root, &item.path, |out| write_all(out, &r.output))?;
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
	let disk = get16(&buf[eocd_rel + 4..]);
	let cd_disk = get16(&buf[eocd_rel + 6..]);
	if disk != 0 || cd_disk != 0 {
		return Err("multi-disk archive not supported".to_string());
	}
	let count16 = get16(&buf[eocd_rel + 10..]);
	let cd_size32 = get32(&buf[eocd_rel + 12..]);
	let cd_off32 = get32(&buf[eocd_rel + 16..]);
	let mut count = count16 as u64;
	let mut cd_size = cd_size32 as u64;
	let mut cd_off = cd_off32 as u64;
	let need64 = count16 == 0xFFFF || cd_size32 == 0xFFFF_FFFF || cd_off32 == 0xFFFF_FFFF;
	if eocd_off >= 20 {
		let mut loc = [0u8; 20];
		read_at(&mut arc, eocd_off - 20, &mut loc)?;
		if get32(&loc) == 0x0706_4b50 {
			let zdisk = get32(&loc[4..]);
			let ztotal = get32(&loc[16..]);
			if zdisk != 0 || ztotal > 1 {
				return Err("multi-disk archive not supported".to_string());
			}
			let zoff = get64(&loc[8..]);
			let mut z = [0u8; 56];
			if zoff > fsize || fsize - zoff < 56 {
				return Err("bad zip64 eocd".to_string());
			}
			read_at(&mut arc, zoff, &mut z)?;
			if get32(&z) != 0x0606_4b50 {
				return Err("bad zip64 eocd".to_string());
			}
			if get32(&z[16..]) != 0 || get32(&z[20..]) != 0 {
				return Err("multi-disk archive not supported".to_string());
			}
			count = get64(&z[32..]);
			cd_size = get64(&z[40..]);
			cd_off = get64(&z[48..]);
		} else if need64 {
			return Err("zip64 locator missing".to_string());
		}
	} else if need64 {
		return Err("zip64 locator missing".to_string());
	}
	if cd_off > fsize || cd_size > fsize - cd_off {
		return Err("bad central directory bounds".to_string());
	}
	let cd_end = cd_off + cd_size;
	if cd_end > eocd_off {
		return Err("central directory overlaps eocd".to_string());
	}
	if count > cd_size / 46 {
		return Err("bad entry count".to_string());
	}
	drop(buf);
	fs::create_dir_all(outdir).map_err(|e| format!("mkdir {}: {}", outdir, e))?;
	let root = fs::canonicalize(outdir).map_err(|e| format!("resolve {}: {}", outdir, e))?;
	if !fs::metadata(&root)
		.map_err(|e| format!("stat {}: {}", outdir, e))?
		.is_dir()
	{
		return Err(format!("not a directory: {}", outdir));
	}
	let pool = WorkerPool::new(nthreads, 0);
	let mut directory = DirectoryReader::new(cd_off, cd_end);
	let mut name_bytes = Vec::new();
	let mut ex = Vec::new();
	let mut lexb = Vec::new();
	let mut pending_small: Vec<PendingSmall> = Vec::new();
	let mut cd_pos = cd_off;
	for _ in 0..count {
		let hdr_end = cd_pos
			.checked_add(46)
			.ok_or_else(|| "bad central directory".to_string())?;
		if hdr_end > cd_end {
			return Err("central directory truncated".to_string());
		}
		let mut ch = [0u8; 46];
		directory.read(&mut arc, cd_pos, &mut ch)?;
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
		let rec_len = 46usize
			.checked_add(fnlen)
			.and_then(|v| v.checked_add(exlen))
			.and_then(|v| v.checked_add(comlen))
			.ok_or_else(|| "bad central directory".to_string())? as u64;
		let next_cd = cd_pos
			.checked_add(rec_len)
			.ok_or_else(|| "bad central directory".to_string())?;
		if next_cd > cd_end {
			return Err("central directory truncated".to_string());
		}
		name_bytes.resize(fnlen, 0);
		directory.read(&mut arc, hdr_end, &mut name_bytes)?;
		let name = String::from_utf8_lossy(&name_bytes);
		ex.resize(exlen, 0);
		directory.read(&mut arc, hdr_end + fnlen as u64, &mut ex)?;
		parse_extra(&ex, &mut uncomp_size, &mut comp_size, &mut local_off, true);
		cd_pos = next_cd;
		if name.ends_with('/') {
			let path = out_path(&root, &name)?;
			ensure_dir(&root, &path)?;
			continue;
		}
		if method != 0 && method != 8 {
			return Err(format!("unsupported method {}", method));
		}
		if method == 0 && comp_size != uncomp_size {
			return Err("store size mismatch".to_string());
		}
		let path = out_path(&root, &name)?;
		if local_off > fsize || fsize - local_off < 30 {
			return Err("bad local header".to_string());
		}
		let mut lh = [0u8; 30];
		read_at(&mut arc, local_off, &mut lh)?;
		if get32(&lh) != 0x0403_4b50 {
			return Err("bad local header".to_string());
		}
		let lfn = get16(&lh[26..]) as u64;
		let lex = get16(&lh[28..]) as u64;
		let mut lusize = get32(&lh[22..]) as u64;
		let mut lcsize = get32(&lh[18..]) as u64;
		let data_off = local_off
			.checked_add(30)
			.and_then(|v| v.checked_add(lfn))
			.and_then(|v| v.checked_add(lex))
			.ok_or_else(|| "bad local header".to_string())?;
		if data_off > fsize || comp_size > fsize - data_off {
			return Err("entry data out of bounds".to_string());
		}
		lexb.resize(lex as usize, 0);
		if lex > 0 {
			read_at(&mut arc, local_off + 30 + lfn, &mut lexb)?;
		}
		let mut unused_off = 0u64;
		let ct = parse_extra(&lexb, &mut lusize, &mut lcsize, &mut unused_off, false);
		if method == 8
			&& uncomp_size > 0
			&& uncomp_size <= CHUNK as u64
			&& comp_size > 0
			&& comp_size <= SLOT_BUF as u64
		{
			let idx = pending_small.len() as u32;
			let mut cbuf = pool.input_buffer(comp_size as usize);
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
				drain_small_extract(&pool, &root, &mut pending_small)?;
			}
			continue;
		}
		drain_small_extract(&pool, &root, &mut pending_small)?;
		let table = ct
			.as_ref()
			.filter(|table| method == 8 && chunk_table_valid(table, uncomp_size, comp_size));
		write_out(&root, &path, |out| {
			if let Some(table) = table {
				return extract_chunked(
					&pool, &mut arc, out, data_off, uncomp_size, want_crc, table,
				);
			}
			extract_serial(
				&mut arc,
				out,
				data_off,
				method,
				comp_size,
				uncomp_size,
				want_crc,
			)
		})?;
	}
	drain_small_extract(&pool, &root, &mut pending_small)?;
	drop(pool);
	Ok(())
}

fn store_entry(out: &mut File, path: &str, buf: &mut [u8]) -> Res<Entry> {
	let mut input = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
	let name = normalize_arcname(path)?;
	let size = file_size(&mut input)?;
	let zip64_local = size >= ZIP64_LIMIT;
	let local_off = out.stream_position().map_err(|e| format!("seek: {}", e))?;
	let h = make_local_header(&name, 0, 0, size, size, zip64_local, false, 0, &[])?;
	write_all(out, &h)?;

	let mut hasher = Hasher::new();
	let mut left = size;
	while left > 0 {
		let n = left.min(buf.len() as u64) as usize;
		input.read_exact(&mut buf[..n]).map_err(|e| format!("read {}: {}", path, e))?;
		hasher.update(&buf[..n]);
		write_all(out, &buf[..n])?;
		left -= n as u64;
	}
	let crc = hasher.finalize();
	out.seek(SeekFrom::Start(local_off)).map_err(|e| format!("seek: {}", e))?;
	let h = make_local_header(&name, 0, crc, size, size, zip64_local, false, 0, &[])?;
	write_all(out, &h)?;
	out.seek(SeekFrom::End(0)).map_err(|e| format!("seek: {}", e))?;

	Ok(Entry {
		name,
		local_off,
		comp_size: size,
		uncomp_size: size,
		crc,
		method: 0,
		zip64_local,
	})
}

enum Input {
	File(String),
	Dir(String),
}

fn collect_path(path: &str, out: &mut Vec<Input>) -> Res<()> {
	let meta = fs::symlink_metadata(path).map_err(|e| format!("stat {}: {}", path, e))?;
	if meta.file_type().is_symlink() {
		return Err(format!("refusing symlink: {}", path));
	}
	if meta.is_file() {
		out.push(Input::File(path.to_string()));
		return Ok(());
	}
	if !meta.is_dir() {
		return Err(format!("not a regular file or directory: {}", path));
	}
	collect_dir(path, out)
}

fn collect_dir(path: &str, out: &mut Vec<Input>) -> Res<()> {
	if path != "." && path != "./" {
		let mut arc = normalize_arcname(path)?;
		if !arc.ends_with('/') {
			arc.push('/');
		}
		out.push(Input::Dir(arc));
	}
	let mut children = Vec::new();
	for entry in fs::read_dir(path).map_err(|e| format!("read_dir {}: {}", path, e))? {
		let entry = entry.map_err(|e| format!("read_dir {}: {}", path, e))?;
		let child = entry.path();
		let child = child
			.to_str()
			.ok_or_else(|| format!("path is not UTF-8: {}", child.display()))?
			.to_string();
		let kind = entry.file_type().map_err(|e| format!("stat {}: {}", child, e))?;
		children.push((child, kind));
	}
	children.sort_by(|a, b| a.0.cmp(&b.0));
	for (child, kind) in children {
		if kind.is_symlink() {
			return Err(format!("refusing symlink: {}", child));
		}
		if kind.is_dir() {
			collect_dir(&child, out)?;
		} else if kind.is_file() {
			out.push(Input::File(child));
		} else {
			return Err(format!("not a regular file or directory: {}", child));
		}
	}
	Ok(())
}

fn store_dir_entry(out: &mut File, arcname: &str) -> Res<Entry> {
	let local_off = out.stream_position().map_err(|e| format!("seek: {}", e))?;
	let h = make_local_header(arcname, 0, 0, 0, 0, false, false, 0, &[])?;
	write_all(out, &h)?;
	Ok(Entry {
		name: arcname.to_string(),
		local_off,
		comp_size: 0,
		uncomp_size: 0,
		crc: 0,
		method: 0,
		zip64_local: false,
	})
}

pub fn handle_compress(archive: &str, files: &[String], nthreads: usize, level: u32) -> Res<()> {
	let mut inputs = Vec::new();
	for path in files {
		collect_path(path, &mut inputs)?;
	}
	if let Ok(archive_abs) = fs::canonicalize(archive) {
		for input in &inputs {
			if let Input::File(path) = input {
				if fs::canonicalize(path).map(|p| p == archive_abs).unwrap_or(false) {
					return Err(format!("archive would overwrite input: {}", path));
				}
			}
		}
	}
	if inputs.is_empty() {
		return Err("no input files".to_string());
	}
	let mut out = File::create(archive).map_err(|e| format!("create {}: {}", archive, e))?;
	let mut entries = Vec::with_capacity(inputs.len());
	if level == 0 {
		let mut buf = vec![0u8; COPY_BUF];
		for input in &inputs {
			match input {
				Input::File(path) => entries.push(store_entry(&mut out, path, &mut buf)?),
				Input::Dir(arc) => entries.push(store_dir_entry(&mut out, arc)?),
			}
		}
		return finish_archive(&mut out, &entries);
	}
	if level > 0 && nthreads > 1 {
		let mut file_indices = Vec::new();
		let mut total = 0u64;
		let mut all_small = true;
		for (idx, input) in inputs.iter().enumerate() {
			if let Input::File(path) = input {
				let sz = fs::metadata(path)
					.map_err(|e| format!("stat {}: {}", path, e))?
					.len();
				if sz > CHUNK as u64 || total + sz > PARALLEL_INPUT_LIMIT {
					all_small = false;
					break;
				}
				total += sz;
				file_indices.push((idx, sz));
			}
		}
		if all_small && file_indices.len() > 1 {
			return compress_small_parallel(
				&inputs, &file_indices, &mut out, &mut entries, nthreads, level,
			);
		}
	}
	let mut pool: Option<WorkerPool> = None;
	let mut small_encoder: Option<Encoder> = None;
	let mut small_input = Vec::new();
	let mut small_packet = Vec::new();
	let mut i = 0usize;
	while i < inputs.len() {
		if let Input::Dir(arc) = &inputs[i] {
			entries.push(store_dir_entry(&mut out, arc)?);
			i += 1;
			continue;
		}
		let Input::File(path) = &inputs[i] else {
			unreachable!();
		};
		let size = fs::metadata(path)
			.map_err(|e| format!("stat {}: {}", path, e))?
			.len();
		if size == 0 {
			File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
			let name = normalize_arcname(path)?;
			let local_off = out.stream_position().map_err(|e| format!("seek: {}", e))?;
			let h = make_local_header(&name, 0, 0, 0, 0, false, false, 0, &[])?;
			write_all(&mut out, &h)?;
			entries.push(Entry {
				name,
				local_off,
				comp_size: 0,
				uncomp_size: 0,
				crc: 0,
				method: 0,
				zip64_local: false,
			});
			i += 1;
			continue;
		}
		if size > 0 && size <= CHUNK as u64 {
			let start = i;
			let mut end = i + 1;
			let mut run_bytes = size;
			while end < inputs.len() {
				let Input::File(next_path) = &inputs[end] else {
					break;
				};
				let sz = fs::metadata(next_path)
					.map_err(|e| format!("stat {}: {}", next_path, e))?
					.len();
				if sz == 0 || sz > CHUNK as u64 {
					break;
				}
				end += 1;
				run_bytes += sz;
			}
			if run_bytes <= SERIAL_SMALL_RUN || end - start >= 2 {
				if run_bytes <= SERIAL_SMALL_RUN {
					let encoder = small_encoder.get_or_insert_with(Encoder::new);
					compress_small_serial(
						encoder,
						&inputs[start..end],
						&mut out,
						&mut entries,
						level,
						&mut small_input,
						&mut small_packet,
					)?;
				} else {
					compress_small_run(pool.get_or_insert_with(|| WorkerPool::new(nthreads, level)), &inputs[start..end], &mut out, &mut entries)?;
				}
				i = end;
				continue;
			}
		}
		let mut input = File::open(path).map_err(|e| format!("open {}: {}", path, e))?;
		let mut entry = Entry {
			name: String::new(),
			local_off: 0,
			comp_size: 0,
			uncomp_size: 0,
			crc: 0,
			method: 0,
			zip64_local: false,
		};
		compress_entry(pool.get_or_insert_with(|| WorkerPool::new(nthreads, level)), &mut input, &mut out, path, &mut entry)?;
		entries.push(entry);
		i += 1;
	}
	finish_archive(&mut out, &entries)?;
	Ok(())
}

pub fn handle_extract(archive: &str, outdir: &str, nthreads: usize) -> Res<()> {
	extract_archive(archive, outdir, nthreads)
}

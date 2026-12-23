use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};

use super::common::SLOT_BUF;

pub(crate) struct Job {
	pub(crate) idx: u32,
	pub(crate) last: bool,
	pub(crate) inflate: bool,
	pub(crate) input: Vec<u8>,
}

pub(crate) struct JobResult {
	pub(crate) idx: u32,
	pub(crate) output: Vec<u8>,
	pub(crate) crc: u32,
	pub(crate) err: Option<String>,
}

pub(crate) struct ReorderBuffer {
	slots: Vec<Option<JobResult>>,
}

impl ReorderBuffer {
	pub(crate) fn new(cap: usize) -> Self {
		let mut slots = Vec::with_capacity(cap);
		slots.resize_with(cap, || None);
		Self { slots }
	}

	// At most slots.len() consecutive job indices are in flight.
	pub(crate) fn put(&mut self, result: JobResult) {
		let i = result.idx as usize % self.slots.len();
		debug_assert!(self.slots[i].is_none());
		self.slots[i] = Some(result);
	}

	pub(crate) fn take(&mut self, idx: u32) -> Option<JobResult> {
		let i = idx as usize % self.slots.len();
		let result = self.slots[i].take();
		debug_assert!(result.as_ref().is_none_or(|r| r.idx == idx));
		result
	}
}

enum Work {
	Job(Job),
	Stop,
}

type Finished = (JobResult, Vec<u8>);

pub(crate) struct WorkerPool {
	work_tx: SyncSender<Work>,
	res_rx: Receiver<Finished>,
	free_input: RefCell<Vec<Vec<u8>>>,
	handles: Vec<JoinHandle<()>>,
	pub(crate) max_inflight: usize,
}

impl WorkerPool {
	pub(crate) fn new(nthreads: usize, level: Compression) -> Self {
		let cap = nthreads + 2;
		let (work_tx, work_rx) = mpsc::sync_channel::<Work>(cap);
		let (res_tx, res_rx) = mpsc::sync_channel::<Finished>(cap);
		let rx = Arc::new(Mutex::new(work_rx));
		let mut handles = Vec::with_capacity(nthreads);
		for _ in 0..nthreads {
			let rx = Arc::clone(&rx);
			let tx = res_tx.clone();
			handles.push(thread::spawn(move || worker_loop(rx, tx, level)));
		}
		WorkerPool {
			work_tx,
			res_rx,
			free_input: RefCell::new(Vec::with_capacity(cap)),
			handles,
			max_inflight: cap,
		}
	}

	pub(crate) fn submit(&self, job: Job) {
		self.work_tx
			.send(Work::Job(job))
			.expect("worker channel closed");
	}

	pub(crate) fn input_buffer(&self, len: usize) -> Vec<u8> {
		let mut buf = self.free_input.borrow_mut().pop().unwrap_or_default();
		buf.resize(len, 0);
		buf
	}

	pub(crate) fn recv(&self) -> JobResult {
		let (result, input) = self.res_rx.recv().expect("worker channel closed");
		let mut free = self.free_input.borrow_mut();
		if free.len() < self.max_inflight {
			free.push(input);
		}
		result
	}
}

impl Drop for WorkerPool {
	fn drop(&mut self) {
		for _ in 0..self.handles.len() {
			let _ = self.work_tx.send(Work::Stop);
		}
		for h in self.handles.drain(..) {
			let _ = h.join();
		}
	}
}

fn worker_loop(rx: Arc<Mutex<Receiver<Work>>>, tx: SyncSender<Finished>, level: Compression) {
	let mut comp = None;
	let mut decomp = None;
	loop {
		let work = {
			let guard = rx.lock().unwrap();
			guard.recv()
		};
		let job = match work {
			Ok(Work::Job(j)) => j,
			Ok(Work::Stop) | Err(_) => break,
		};
		let result = if job.inflate {
			inflate_job(decomp.get_or_insert_with(|| Decompress::new(false)), &job)
		} else {
			deflate_job(comp.get_or_insert_with(|| Compress::new(level, false)), &job)
		};
		if tx.send((result, job.input)).is_err() {
			break;
		}
	}
}

fn deflate_job(comp: &mut Compress, job: &Job) -> JobResult {
	comp.reset();
	let crc = crc32fast::hash(&job.input);
	let mut out = Vec::with_capacity(SLOT_BUF);
	let flush = if job.last {
		FlushCompress::Finish
	} else {
		FlushCompress::Sync
	};
	let mut in_pos = 0usize;
	loop {
		let before_in = comp.total_in() as usize;
		let before_out = comp.total_out() as usize;
		let status = match comp.compress_vec(&job.input[in_pos..], &mut out, flush) {
			Ok(s) => s,
			Err(e) => {
				return JobResult {
					idx: job.idx,
					output: Vec::new(),
					crc: 0,
					err: Some(format!("deflate failed: {}", e)),
				}
			}
		};
		let din = comp.total_in() as usize - before_in;
		let dout = comp.total_out() as usize - before_out;
		in_pos += din;
		if job.last {
			if status == Status::StreamEnd {
				break;
			}
		} else if in_pos == job.input.len() && out.len() < out.capacity() {
			break;
		}
		if din == 0 && dout == 0 {
			return JobResult {
				idx: job.idx,
				output: Vec::new(),
				crc: 0,
				err: Some("deflate stalled".to_string()),
			};
		}
	}
	JobResult {
		idx: job.idx,
		output: out,
		crc,
		err: None,
	}
}

fn inflate_job(decomp: &mut Decompress, job: &Job) -> JobResult {
	decomp.reset(false);
	let mut out = Vec::with_capacity(SLOT_BUF);
	let mut in_pos = 0usize;
	let mut stream_end = false;
	loop {
		let before_in = decomp.total_in() as usize;
		let before_out = decomp.total_out() as usize;
		let status = match decomp.decompress_vec(&job.input[in_pos..], &mut out, FlushDecompress::None)
		{
			Ok(s) => s,
			Err(e) => {
				return JobResult {
					idx: job.idx,
					output: Vec::new(),
					crc: 0,
					err: Some(format!("inflate failed: {}", e)),
				}
			}
		};
		let din = decomp.total_in() as usize - before_in;
		let dout = decomp.total_out() as usize - before_out;
		in_pos += din;
		if status == Status::StreamEnd {
			stream_end = true;
			break;
		}
		if in_pos == job.input.len() {
			break;
		}
		if out.len() == out.capacity() {
			return JobResult {
				idx: job.idx,
				output: Vec::new(),
				crc: 0,
				err: Some("inflate buffer full".to_string()),
			};
		}
		if din == 0 && dout == 0 {
			return JobResult {
				idx: job.idx,
				output: Vec::new(),
				crc: 0,
				err: Some("inflate stalled".to_string()),
			};
		}
	}
	let crc = crc32fast::hash(&out);
	let err = if job.last {
		if !stream_end {
			Some("truncated deflate stream".to_string())
		} else {
			None
		}
	} else if in_pos != job.input.len() {
		Some("trailing compressed data".to_string())
	} else {
		None
	};
	JobResult {
		idx: job.idx,
		output: out,
		crc,
		err,
	}
}

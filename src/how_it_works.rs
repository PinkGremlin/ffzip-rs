//! ZIP has been around since the 1980s; the interesting part in ffzip-rs is
//! deciding what can be done independently and how to put the pieces back in a
//! form every ZIP reader understands. This page follows that path from input
//! paths to extracted files.
//!
//! # Entry list before bytes
//!
//! Compression starts by turning input paths into an ordered list of directory
//! and file entries. `collect_dir` walks each directory, records a directory
//! entry (including empty directories), sorts children by their path text and
//! recurses. Root paths are checked with `symlink_metadata`; children use the
//! directory entry's file type, so a normal recursive walk does not need an
//! extra stat call per item. Symlinks and non-regular files are rejected.
//!
//! Names are normalized to forward slashes. Leading `/` and `./` are removed,
//! `..` components are refused, and the archive path itself cannot appear in the
//! input set. Everything after discovery writes entries in this same order, so
//! worker completion order never affects the archive.
//!
//! # Three compression paths
//!
//! The archive writer chooses a path per member:
//!
//! - Level 0 and empty files use stored entries. Bytes are copied through
//!   fixed-size buffers while CRC-32 is updated; the local header is rewritten
//!   with the final CRC and sizes.
//! - Files up to 1 MiB go through the small-file path. Consecutive small files
//!   can share one `Encoder` and input buffer. When multiple workers are requested
//!   and the whole input is at most 32 MiB of small files, scoped threads
//!   compress files independently (up to 32 workers), with one `Encoder` and one
//!   reusable input buffer per thread. Results are stored by file index and
//!   written in the original entry order.
//! - Larger files are split into 1 MiB chunks. Chunks are read at known offsets,
//!   queued to the bounded worker pool, and written back through a reorder
//!   buffer. Each non-final chunk ends with a DEFLATE sync-flush boundary and the
//!   last chunk carries the final block.
//!
//! If a member's compressed output is not smaller than the original, the writer
//! rewinds to the data start, copies the raw bytes instead, truncates the file
//! at the stored end, and rewrites the local header with method 0.
//!
//! # Match tables with a generation number
//!
//! The DEFLATE encoder is a 32 KiB-window matcher with several lookup
//! structures: a 65,536-entry four-byte hash head table, a chain of previous
//! positions (indexed by position modulo 65,536), a 65,536-entry eight-byte hash
//! table for long candidates, and a 32,768-entry table holding two recent
//! occurrences of each three-byte prefix.
//!
//! Starting a new file or chunk used to mean clearing those tables. Now every
//! stored position packs a 12-bit generation number above the 20-bit position.
//! Resetting increments the generation; entries whose generation does not match
//! the current one become `NONE` without a branch (the comparison produces a mask
//! that is either all ones or all zeroes). The generation wraps after 4,095 files
//! or chunks, at which point the tables are cleared once and the counter starts
//! again at 1. Tables start at zero, so generation 0 is always stale.
//!
//! Levels 1 through 9 adjust chain depth, the point where a match is considered
//! good enough, lazy-lookahead depth, maximum lazy length, and maximum match
//! length. The encoder probes the hash chain, the long candidate when it differs
//! from the head, and up to two recent three-byte candidates. On a mismatch
//! streak of 64 bytes, content-driven strategy modules take over. A periodic
//! strategy recognizes local runs that repeat with a period of 1 to 4 bytes
//! for at least 256 bytes and emits seed literals plus match tokens. A stored
//! strategy samples 256-byte windows for high byte diversity; runs of at least
//! 1 KiB bypass match probing and become raw stored ranges, while shorter
//! high-entropy runs still skip probing and stay literal. The mixed block
//! encoder aligns stored blocks between planned coded runs and keeps the mixed
//! stream only when its exact bit cost beats the all-coded baseline. Inputs of
//! at least 16 KiB that repeat with a period of 1 to 4 bytes take a separate
//! periodic encoder that builds one compact tree.
//!
//! # Exact-cost block planning
//!
//! Matches and literals become a token stream. Rather than emitting one dynamic
//! block blindly, the planner builds a balanced tree of frequency histograms for
//! token ranges larger than 32,768 tokens, counts each token once at the leaves,
//! and computes both dynamic and fixed Huffman costs at every node. A split is
//! kept only when the exact coded cost of its children is lower than one block
//! covering the whole range, including tree headers, run-length encoded code
//! lengths, and match extra bits. The final winner is compared with stored
//! blocks too.
//!
//! Code lengths are limited with a compact length-limited builder. The emitter
//! writes canonical codes, run-length encoded trees, and combines length,
//! distance, and extra bits into one 64-bit value for the word writer. Lookup
//! tables hold distance-extra costs and packed distance codes, keeping the hot
//! probe and emit paths free of repeated logarithm calculations.
//!
//! # The chunk index in the local header
//!
//! A file larger than 1 MiB stores one local header followed by a normal DEFLATE
//! stream, but the stream is built from independently compressed chunks. The
//! local header carries a private extra field (id `0xCAFE`, magic `0x5A465A31`)
//! with the chunk size, chunk count, and one compressed length per chunk. The
//! header is written with placeholder sizes, then rewritten after all chunks
//! have been written. ZIP64 extra fields are added when 32-bit sizes or offsets
//! are not enough.
//!
//! Standard readers ignore the unknown extra field and inflate the concatenated
//! stream. ffzip-rs reads the table to hand each compressed chunk to a worker in
//! parallel, then checks every inflated chunk length and the member's total size
//! and CRC.
//!
//! # Buffers, queues, and extraction
//!
//! The worker pool uses bounded synchronous channels for work and results.
//! Workers pull jobs through a shared receiver, create their encoder or
//! decompressor on first use, and return their input buffer to a free list so
//! buffer allocation stays bounded by the in-flight window (worker count plus
//! two). A reorder buffer holds out-of-order results until the writer asks for
//! the next index.
//!
//! Extraction first validates the central directory and end-of-archive records,
//! including the ZIP64 locator and record when present. Entry names are checked
//! under the canonical output directory, symlinks are refused, and local-header
//! data offsets and central-directory bounds are validated before reading payload
//! bytes. Small DEFLATE entries (at most 1 MiB) and chunked entries with a valid
//! ffzip table are inflated in parallel; everything else goes through a streaming
//! serial inflater with fixed buffers. Each output is written to a temporary file
//! in its destination directory and renamed only after size and CRC checks pass.

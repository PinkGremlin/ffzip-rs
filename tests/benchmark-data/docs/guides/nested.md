# Nested Folder Notes

This file lives below two nested directories so the benchmark exercises
recursive directory discovery and longer archive member names.

Checklist for release archives:

1. Include every nested directory.
2. Preserve empty directories through explicit directory entries.
3. Keep member order deterministic across runs.
4. Use forward slashes in ZIP member names on every platform.
5. Verify extracted bytes against the original tree.

The nested guides folder intentionally contains prose, headings, lists, and
repeated domain words to produce a realistic mixed compression profile rather
than a single repeated byte pattern.

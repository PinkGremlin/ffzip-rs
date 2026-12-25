# Archive Worker Guide

The archive worker reads a queue file, orders jobs by priority, and copies each
source file into the output tree. Jobs are identified by a numeric id and keep
their original relative destination under the output directory.

## Queue format

Each non-empty line contains six pipe-separated fields:

    id|source|destination|priority|retries|flags

Lines beginning with a hash mark are comments. Blank lines are ignored. Lower
priority numbers run first, and equal priorities are processed in id order.

## Retry behavior

A job is attempted at least once. When a copy fails and retries remain, the
worker records the error and tries again. After the final attempt fails, the job
is counted in the summary and its id is kept for diagnostics.

## Output summary

After every job finishes, the worker prints the number of completed, skipped,
and failed jobs together with the total copied byte count. A run exits with a
success status only when no jobs failed.

## Operational notes

Keep source and destination paths distinct. Avoid writing the output directory
inside a source directory that is currently being archived. Use absolute paths
for scheduled runs and relative paths for local experiments.

### Example

    worker queue.txt restored

The command copies each queued source under restored, preserving nested
directories and file names exactly as they appear in the queue.

# 06 — Phases, milestones and estimates

Estimates assume one senior developer full time with AI assistance. The
developer runs all builds and tests. Ranges are honest: the low end is
"translation goes as the code map suggests", the high end includes
protocol surprises found only against a live 26.10 cluster. Phases 1–2
are mostly translation; 3–6 are mostly new code; 7 is packaging. The 0.1
release is at the end of Phase 7.

| Phase | Name | Weeks | Cumulative |
|---|---|---|---|
| 0 | Bootstrap and header rewrite | 1–2 | 2 |
| 1 | Foundations (`ic_port`, `ic_util`, `ic_comm`, `ic_protocol`) | 3–4 | 6 |
| 2 | Configuration read (`ic_apic`) | 2 | 8 |
| 3 | Transport, threads, membership, node failure | 4 | 12 |
| 4 | Dictionary and records | 3 | 15 |
| 5 | Transactions and key operations | 4–5 | 20 |
| 6 | Our own names; the Wireshark dissector; key operations completed: tables with BLOB columns, the reply timeout, unique keys, every row size | 5–6 | 26 |
| 7 | C API, documentation, examples in Rust and C, release 0.1 | 3–4 | 30 |
| 8 | 0.2: the executor, scans (asynchronous, synchronous, through the executor), character sets from the data nodes | 8–9 | 39 |
| 9 | 0.3: basic interpreter, AUTO_INCREMENT, tables without a primary key | 4–5 | 44 |
| 10 | Scans completed: four receivers per fragment for committed reads, a fanout table's scans pruned, closing a scan at once | 2 | 46 |
| 11 | Hardening, and what early applications need | open | |
| 12 | BLOB, TEXT and JSON by key, in all three models | about 7 | |
| Later | After the first version: TLS, location domains, scans of BLOBs, neighbour-weighted collations, the C++ header, events, DDL, pushdown joins, … | open | |

**Replanned 2026-10-08** by the author. 0.1 is now the key operations
made complete and the C API with its documentation and examples; the
interpreter moves from before 0.1 to 0.3, after scans, and starts basic;
AUTO_INCREMENT comes with it; TLS and location domains are not in these
phases. Later the same day the author moved latin1 from phase 6 to phase
8, before the ordered range scans that first need it. Phases 0–5, sized at 20 weeks, were built between 2026-09-18 and
2026-09-25; the sizes of phases 6–9 keep the original unit so that the
phases compare with each other, not as a calendar.

**Replanned 2026-10-20** by the author, once phase 9 was done: phase 10
is the three scan items left from phase 8, and then the work stops to
harden the code and to see whether early applications need anything
more (phase 11). Much of the rest is not needed in a first version and
is later, after it. Phase 10's size is an estimate of ours.

**Planned 2026-11-11** by the author, after release 1.0.0: BLOB, TEXT
and JSON by key move from Later into phase 12, whose size is an
estimate of ours. It goes to `trunk` only, for release 1.1.0.

## Phase 0 — Bootstrap and header rewrite (1–2 weeks)

- Move every existing C directory and build file into `legacy-c/`
  (`git mv api bootstrap build_test cfg cluster_client cluster_mgr
  cluster_server comm doc/bootstrap.txt examples fileserver include pcntrl
  port protocol repserver scripts test util CMakeLists.txt Makefile.am
  configure.ac FindGLIB2.cmake bootstrap.sh.in setup.sh.in count_line.sh.in
  legacy-c/`), add `legacy-c/README.md` saying it is unbuilt reference
  code, replace the root `LICENSE` with MIT, keep `doc/rust/` at the root.
- `rustup` on the development machines; `rust-toolchain.toml`,
  `rustfmt.toml`, `clippy.toml`, `deny.toml`; `cargo xtask` with `check`,
  `style`, `header`, `test-integration` and `tags` (vim tags over Rust and
  C, replacing `git_tags.sh`).
- Workspace with all crates as empty libraries so the dependency graph is
  enforced from the first commit.
- **Rewrite `ic_apid.h`** to chapter 04: records, args structs, flat
  functions, no savepoints, no cluster ids, RonDB 26.10 types. This is the
  design review artefact; the Rust follows it.
- A RonDB 26.10 development cluster: build a RonDB tree with NDB, or
  use the docker images; document start/stop in `doc/dev-cluster.md`.
- Exit: `cargo build --workspace` on the empty workspace; header reviewed.

## Phase 1 — Foundations (3–4 weeks)

Translate the surviving parts of `port/`, `util/`, `comm/`, `protocol/`
per [03-module-map.md](03-module-map.md), in dependency order. Port
`test/test_unit.c` (types 1–6, 8) and `test/test_comm.c`. Each crate gets
its `MODULE.md` with the "Rust notes for C readers" section.

- Exit: unit tests pass on Linux (epoll) and macOS (kqueue); a loopback
  client/server exchange over `Connection` with a reader and a writer
  thread works; the option parser handles the `ic_apid_entries[]` set.
- Proof: `cargo test -p ic_port -p ic_util -p ic_comm -p ic_protocol`.

## Phase 2 — Configuration read (2 weeks)

- `mgm_client.rs`: connect, `get nodeid`, `get config_v2`, `get status`,
  `get connection parameter`; keep the connection for later use.
- `conf_blob.rs`: v2 decode into generic sections; `conf_param.rs`: the
  API-node subset table verified against 26.10's parameter ids
  (chapter 05 §5.2); `data.rs`: typed config.
- `tools/ic_config_dump`.
- Exit: node id allocated from a live 26.10 management server; every
  node and TCP section printed; the typed config matches the output of
  the reference's configuration tool for the parameters we type.
- Proof: `cargo run -p ic_config_dump -- localhost:1186`;
  `cargo test -p ic_apic`.

## Phase 3 — Transport, threads, membership, node failure (4 weeks)

- `ic_signals`: header codec, block references, signal table,
  `membership.rs`; fuzz target for the header decoder (built in phase
  11, §11.3).
- `ic_apid`: translate send threads, receive threads (receive + route
  only), heartbeat thread, adaptive send, `global.rs`, `program.rs`,
  `connection.rs` (`poll`/`send`/`flush`). Implement the 4-integer hello
  and the TLS-capable auth line (cleartext).
- Node failure: missed heartbeats, `NODE_LOST_REP`, `NODE_LOST_DONE_REP`,
  per-thread node-down notices, reconnect with backoff, `HEARTBEAT_REF`
  handling.
- Exit: the port of `test_api_basic` connects to all data nodes of a
  2-node cluster, receives `HEARTBEAT_CONF` from each, stays connected
  for 10 minutes, survives a data node restarted from the management
  client and a restart of the management server, reconnects; unknown
  signal numbers are logged and dropped; `IC_DEBUG` signal tracing
  prints every signal.
- Proof: `IC_TEST_CONNECTSTRING=localhost:1186 cargo test -p ic_apid
  --features integration connect`.

## Phase 4 — Dictionary and records (3 weeks)

- `dict.rs` codecs: `TABLE_DESC_REQ/CONF/REF`, the property stream,
  TableProps keys and defaults for 26.10, `LIST_OBJECTS`.
- `dict_client.rs`: `table_bind`/`index_bind` send and parse; hash map
  fetch; global cache with ref counts and versions.
- `record.rs`: `FieldSpec` → `Record` with validation; default record;
  full `FieldType` list with sizes.
- `tools/ic_desc`.
- Exit: `ic_desc` matches the reference's table description tool for a
  table with every column type, a unique index and an ordered index;
  `ALTER TABLE` bumps the version and the next bind refetches.
- Proof: integration group `dict`.

## Phase 5 — Transactions and key operations (4–5 weeks)

- `hash.rs`: MD5 and XXH3 64-bit (not XXH64; see 05 §6.3), distribution
  key assembly from a record,
  fanout tables, hash map lookup, replica selection (read backup, fully
  replicated).
- `transaction.rs`: coordinator records allocated per thread per node,
  ids, start/execute/commit flags, completion accounting (05 §6.6),
  `COMMIT_REQ`, `ROLLBACK_REQ`, `COMMIT_MARKER_FREE_ORD`, node-failure
  outcomes, `DEADLOCK_FOUND_REP`.
- `coord.rs` codecs; `coord_handlers.rs`; `row_codec.rs` (record ↔
  `KEY_DATA_ORD`, `COLUMN_DATA_ORD`, `ROW_DATA_REP`) for every type;
  `query.rs`; unique key operations via `UNIQUE_OP_REQ`.
- Error table with classification and our own messages.
- `tools/ic_bench` (PK read, PK write). As built (2026-09-22): one
  thread, `--depth` batches (two by default) of `--batch` (200 by
  default) committed reads or updates in flight, each operation its own transaction
  hinted to the node holding its row; a batch is defined again the
  moment it is done, while the others are still out, so the data nodes
  have work while the thread packs and unpacks. `--depth 1` is the
  lock-step form, which the numbers below were measured with.
  `--threads` runs that many user threads on the one global, each with
  its own connection and share of the keys; `--callbacks` completes
  the queries through callbacks instead of the executed list, the same
  work by the other path. Reports operations per
  second, per thread too, and the time from send to done of a batch,
  at the median, 99th percentile and worst. Measure a release build.

  **Baseline, 2026-09-22**, release build, one thread, a two-node
  RonDB 26.10 cluster on the same machine as the client, a table of
  two INT columns, 100 operations in flight: committed reads 311 000
  per second, a batch taking 306 µs at the median and 534 µs at the
  99th percentile; updates 84 500 per second, a batch 1.18 ms at the
  median, 1.5 ms at the 99th and 11 ms at worst. About 3 µs per read
  on the API side, with one socket write per operation, which was the
  send path before step 4 of the thread plan.

  **What that cost, 2026-09-22.** The reference's benchmark (a tool of
  the reference API) on the same cluster, two threads, 100 transactions
  in flight per thread and ten reads in each, did 1 425 000 reads per
  second,
  and the author saw the data nodes use about four times the CPU for
  `ic_bench` at a quarter of the rate. One packet per operation is the
  reason: each packet costs a data node a receive, an execution round
  of one signal, and a reply packet, where a hundred operations in one
  packet cost it one of each. Step 4 gathers a batch into one write
  per node.

  **After step 4, 2026-09-22**, same cluster, table and settings:
  committed reads 734 650 per second, a batch of 100 taking 133 µs at
  the median, 176 µs at the 99th percentile and 291 µs at most;
  updates 179 940 per second, a batch 547 µs at the median, 750 µs at
  the 99th and 11.7 ms at worst. The adaptive send and `--force` give
  the same figures, as a thread sending alone in lock step never has
  its sends held. That is 2.4× the reads and 2.1× the updates from one
  write per node instead of one per operation. The data nodes felt it
  more: `top` showed the data node at 400% during the read run before and
  135% after, which is 12.9 µs of data-node CPU per read down to 1.8,
  seven times less per operation.

  **With the pipeline, 2026-09-22**, `--depth` batches of 100 in
  flight: depth 1 (lock step) 731 000 reads per second, a batch 97 µs
  from send to done at the median; depth 2 970 000–981 000, 145 µs;
  depth 4 859 000, 323 µs; updates at depth 2 288 700, 603 µs. Depth 2
  is where one client thread saturates with this build: `ic_bench`
  uses about the same CPU at depths 2 and 4, and depth 4 only
  lengthens the queue. The data nodes are not the limit: at depth 4
  the data node carried half its depth-2 load for 90% of the work, and
  at depth 1 the same load as at depth 4 for 85% of it, so the cost per
  operation there depends on how the traffic bunches, and more in
  flight per client is cheaper for them. Per thread the client rate is
  above the 713 000 of the reference's benchmark, which had ten reads
  per transaction. The like-for-like run of that benchmark (one thread,
  one read per transaction, 100 transactions in flight, one a round) is
  still to be made, and so is the split of the client's CPU between its
  user thread and its
  receive thread, which decides whether more user threads scale before
  step 5 of the thread plan (several receive threads).

  **Where the client's time went, 2026-09-22** (`sample` over ten
  seconds of the depth-2 read run, one sample a millisecond): the
  receive thread was idle 73% of the time, in `kevent`, and the user
  thread busy 92% of it. Of the user thread's time, 31% was in
  `coord_record`, which scanned every coordinator record this thread
  held, and checked every record's link, to find a free one; about
  13% in freeing a transaction, which scanned the active list to take
  it out, and in naming the transaction a reply is for, which scanned
  it again; about 23% in malloc, free and memmove, mostly the vectors
  a signal arrives in, allocated by the receive thread and freed by
  the user thread, and the key, attribute and row vectors a query is
  defined with; 5% in the socket writes; 3% unpacking rows. The three
  scans were made constant time on the spot (free records kept per
  node, the active list a map by coordinator record, the row buffer
  kept across executions); the allocations are phase 7's "allocation
  removal", whose largest part is giving signals pages of their own as
  the C does (`IC_SOCK_BUF_PAGE`) rather than a vector each.

  **With the scans gone, 2026-09-22**: at batch 100, depth 1 gained
  10% and depth 2 5% for 5% and 20% less client CPU, and depth 4 went
  from falling behind depth 2 to twice depth 1, the user thread no
  longer the ceiling. The batch size then turned out to matter more
  than the depth: `--batch 400 --depth 1` 1 407 800 reads per second,
  182 µs a batch; `--batch 200 --depth 2` 1 746 440, 158 µs a batch,
  from one thread, with the same 400 in flight as batch 100 at depth
  4. A round costs both sides a fixed part, the write, the receive,
  the execution round and the reply packets, and 200 operations a
  packet amortise it far better than 50. That one thread is above the
  whole two-thread run of the reference's benchmark, which had ten
  reads a transaction against our one, so the phase-5 exit criterion
  holds for one thread pending the like-for-like run. Still to settle:
  the data nodes' CPU per operation rose with the load at batch 100 (4×
  the CPU for 2× the work at depth 4). The data nodes' CPU reading
  settled it: batch 200 at
  depth 2, half the packets of batch 100 at depth 4 for the same 400
  in flight, took the nodes from 260% to 180% while the rate rose 20%,
  about 40% less data-node CPU per read. The nodes' cost is per round,
  not per operation, and operations per packet is the lever; the
  tool's defaults are batch 200, depth 2. Updates at those defaults:
  481 800 per second, 721 µs a batch, measured through callbacks
  (`--callbacks`), which read the same as the executed list for reads.

  **Over threads, 2026-09-22**, at those defaults, 400 in flight per
  thread: one thread 1 730 000 reads per second, 160 µs a batch; two
  threads 2 345 000, 1 172 000 each, 264 µs; four threads 2 816 000,
  704 000 each, 491 µs. The batch time growing with the thread count
  at the same depth says the rounds queue at something shared. The
  four-thread sample said which: the receive thread was still 31%
  idle, and the user threads 54% idle, waiting for replies, so nobody
  on the client was saturated and the queue was at the data nodes,
  which share this laptop's cores with the client. Step 5 of the
  thread plan is not called for at this rate; the receive thread
  would carry about 4 million reads a second before it is. The send
  pool never ran: with four threads the sends to a node were still
  about 120 µs apart, above the adaptive send's limit, so nothing was
  held. Of the client's remaining CPU per operation, a quarter is
  malloc, free and memmove, phase 7's allocation removal; the vector
  of started nodes that every transaction start allocated was made a
  buffer the connection keeps.

  **Against the reference API, 2026-09-22.** The reference's benchmark,
  run like for like on the same cluster, one read per transaction and
  the same operations in flight, delivered slightly fewer reads per
  second than `ic_bench` and used slightly less CPU doing it: the same
  work at the same cost, within the noise of one machine. The phase-5
  exit criterion, within 2× of the reference API on one thread, is met
  at parity. Phase 7's 20% target is now a statement about CPU per
  operation, and the sample says where ours goes: the quarter in
  allocation.

  **Allocation removal, first try, 2026-09-23, rolled back.** Taking
the send side's allocations away (the sections into buffers kept per
query, then per connection; the distribution key on the stack; a
transaction's queries inline) cut the client's CPU and still lost:
1.60 to 1.64 million reads a second against 1.73, the batch 194 µs
against 166, at the same rate with `--force`. Spinning before sleeping
in the user and receive threads, the data nodes' answer to a thread
that goes idle sooner, won part of it back. What stayed unexplained is
likely cache: 400 query objects' buffers are colder than the
allocator's just-freed blocks, and the transaction grew a cache line.
The 1 000-row benchmark magnifies every client microsecond, as the
data nodes serve it from cache; the next try measures on a million
rows. The code went back to the version measured at 1.73 million.

  **Signals in pages, 2026-09-23.** The measured costs were on the
  receive side: the read buffer moved its whole remainder to the front
  once per signal consumed, and every signal became a 64-byte structure
  with its words in an allocation of their own, made on the receive
  thread and freed on the user thread. Now the reader consumes by
  offset and compacts once per read; the receive thread copies a small
  signal straight from the read buffer into the user thread's page for
  the round, which goes through the inbox whole and comes back emptied;
  the user thread reads every signal in place (chapter 02, "Signals in
  pages"). On `t9` at the defaults, a million rows: 1 757 000 reads a
  second at 665 ns of client CPU per read, against 1 730 000 at 753 ns
  before, 12% less. A step before, taking the transaction's two query
  lists off the heap into the queries (the C's intrusive list) measured
  within the noise, 626 to 782 ns against 657 to 756 ns across depths,
  and was rolled back: the send side's small, same-thread allocations
  are cheap, and the object that grows by their removal costs more.

  **A correction, 2026-09-23.** The million-key runs of `t9` above,
  E's 1 757 000 at 665 ns among them, read rows that were never
  written: the table had been prepared with a thousand keys. A committed
  read of a missing row fails its query and commits its transaction,
  and the bench counted transactions, so the runs passed; updates
  failing to a man gave it away. The bench now counts a failed query
  as a failed operation. The comparisons between builds hold, each
  having done the same work, but the workload was not the one meant.

  **Requests packed at define, 2026-09-23.** A request is encoded whole
  when its query is defined, into a staged buffer per node the
  connection keeps, its sections built in two scratch buffers the
  connection keeps; the send only sets the start, execute and commit
  bits in its flags word and hands the staged buffer over as the
  outgoing one, without a copy. A query's execution state shrinks by
  36 bytes, the two section allocations and the encoder's are gone, and
  the send loop touches one word a query. A request that does not go
  after all, rolled back or lost before the send, is cut out when the
  send happens. On a million real rows, four threads, against the same
  build without it: 4 336 000 reads a second at 754 ns per read against
  4 318 000 at 785 ns; one thread with it, 1 770 000 and 1 789 000 at
  676 and 670 ns. Reads of missing rows, one thread, the same
  comparison: 638 ns against 665. About 4% less client CPU either way,
  and the first change to
  the send side that measured better: it keeps the layout that had
  won, the sections built together at define and read in order, and
  removes a pass over them.

  **The hint's key on the stack, 2026-09-23.** `hint_for_key` builds
  the distribution key in a 128-byte array on the stack, falling back
  to the heap for a longer key, instead of in a vector per transaction.
  The hint comes before the transaction and its request, so the key
  section packed at define cannot serve it; the bytes and the rules
  are the same. One allocation less a transaction, kept by the author
  after measuring; its share is below what two runs resolve. With it,
  the order set for the allocation work is done: the intrusive query
  lists (D) measured no better and were rolled back, the arena (A) is
  what packing at define (B) became, and signals in pages (E, E2) and
  packing at define (B) are the ones that paid.

  **A whole row unpacked from its signal, 2026-09-23.** A read's row
  went from its signal into a buffer each query keeps, then into the
  attribute row. When it comes whole, as a committed read's always does
  and another's does when the confirmation has already given its
  length, it is unpacked straight from the page into the attribute row;
  a large row is then copied once after `recv`, into its final place.
  On the wide table, by reference at the default limit: 16 KB rows 2 426
  and 2 428 ns per read against 2 718 and 2 724, user time 1 320 against
  1 660; 29 KB rows 4 821 and 5 166 against 5 239 and 5 546, user time
  2 060 against 2 580, the difference a row's copy at about 20 GB/s.
  The rate at 16 KB came out lower than on the earlier day, 566 000
  against 620 000, with the client using less, so the limit there is
  not the client; the effect on `t9`'s small rows was not measured
  apart.

  **Reading a socket again, 2026-09-23.** After a read, the receive
  thread reads the same socket again without waiting (`recv` with
  `MSG_DONTWAIT`, the socket left blocking for the writes), up to four
  times, but only while a read fills all the room it was given, the
  author's rule: a read that comes short took all there was. Reading
  again after every read found nothing nine times in ten and saved
  nothing, `kevent` already waking the thread as data came. With the
  rule, on `t9` no read ever filled its room, so nothing changes and
  nothing is paid (732 to 738 ns at four threads either way); on 29 KB
  rows the reads made again found data all but once or twice in a
  hundred thousand, user time fell 12% (1 800 against 2 040 ns), the
  preemptions by a third, and CPU per read to 4 595 and 4 655 ns
  against 4 705 and 5 115. The default is four
  (`ApidGlobal::set_extra_reads`, `--extra-reads`).

  **Commit acknowledgements go with the next send, 2026-09-23.** An
  update cost about 1 150 ns of client CPU against 670 for a read, half
  of it system time. A profile of updates showed the client waiting
  most of the time, the user thread 65% idle and the receive thread
  91%, and of the user thread's work 27% in `sendto`, four fifths of
  it at the end of `poll`: every committed write whose confirmation
  carries a marker is acknowledged, and each poll wrote its
  acknowledgements as it made them. They now wait in the node's
  outgoing buffer and go with the next send's requests, in one write; a
  poll writes them itself once they have waited 1 ms or when nothing is
  in flight, and closing a connection writes what waits. Writes per
  1 000 updates fell from 44 to 13, a little over one per node per
  batch, and client CPU per update from 1 150 to 1 007 and 1 089 ns;
  the rate, set by the data nodes' commit, stayed at about 460 000.

  **Spinning in the receive thread, 2026-09-23, not kept.** Checking
  the sockets without waiting for up to 10, 50 or 200 µs after a
  round, before blocking in `kevent`, as the data nodes spin before
  they sleep, lowered performance in the author's runs, and was taken
  out again. Likely because, with the reads made again after a full
  read, the receive thread already takes what has arrived before it
  blocks, and a spin then only takes CPU from the data nodes, which
  share this machine's cores. The poll set keeps its event buffer
  between checks.

  **Several receive threads, 2026-09-23.** Built as step 5 of the
  thread plan (`GlobalOptions::receive_threads`), one by default. With
  two data nodes on this machine, two receive threads, one per node,
  against one: at 1, 4 and 8 user threads the rate was the same or a
  little lower and client CPU 10 to 14% higher (1: 730 against 660
  ns; 4: 770 to 810 against 711 to 717; 8: 864 to 874 against 757 to
  759), each user thread now getting a post from each receive thread,
  with the locks and wake-ups that go with them. One receive thread
  carried 6 110 000 to 6 180 000 committed reads a second from eight
  user threads without being the limit. Several are for machines with
  many data nodes and cores, measured the same way
  (`ic_bench --receive-threads`).

  On Linux, 32 CPUs, the same two data nodes, it is otherwise: one
  receive thread becomes the limit between four and eight user
  threads. One user thread: two receive threads cost 10% more CPU for
  the same rate, as on the Mac. Four: 5 050 000 and 5 560 000 reads a
  second against 4 750 000 and 4 930 000, CPU per read the same. Eight:
  with one receive thread the rate stopped at 5 320 000 to 5 480 000,
  the batch time doubled to 485 µs and each user thread fell to 670 000
  a second, the rounds queuing at the receive thread; with two, 7 120
  000 in one run and 5 620 000 in the other, where thread placement on
  32 cores, shared with the data nodes, likely made the spread. The
  Mac's faster cores were all busy, so its client never outran one
  receive thread. Linux counts voluntary switches: 20 to 45 sleeps per
  1 000 reads. With two data nodes, two receive threads is the most.

  The i9-13900K is hybrid: CPUs 0 to 15 are eight performance cores
  with two threads each, 16 to 31 sixteen efficiency cores. Pinned,
  the side on the efficiency cores sets the ceiling. The client on
  them, the data nodes on the performance cores: about 3.5 million
  reads a second, a single read costing 1 010 ns of client CPU against
  690. The other way round: 2.2 million whatever the user and receive
  threads, the batch time doubling with the user threads, and each data
  node with four threads busy, its receive thread at 93 to 100% and the
  others at 60%, the 270% `top` showed in total. The data nodes had
  sized their threads for a small machine when they started; more
  receive threads per data node, and the performance cores for them,
  are the fix on that side. Unpinned, the client taking whatever was
  free, did best, 5.3 to 7.1 million with eight user threads.

  **Checks by event, lists by work, lookups by index, 2026-09-23.** A
  Linux profile showed every poll walking all transactions in flight
  for lost links (7.5%), the send walking them all to find those with
  work, and the map from a coordinator's pointer to its transaction, a
  B-tree, costing 9 to 10% in searches, inserts and splits. Now a count
  of link and node changes, raised after each is published, lets a
  poll skip the failure checks when nothing has changed since it last
  ran them; a transaction with something to send is put on a list the
  send takes; a node is found by id through a table; and our pointer
  for a coordinator's record encodes the record's place, its top bit
  marking it and bit 0 left for the acknowledgement flag, so that
  `active` is a vector indexed by it and a reply finds its transaction
  in one load. Measured against data nodes that turned out to be a
  debug build, which halved every build's rate and doubled its system
  time alike; the client's user time does not depend on them: per read
  at depth two, 591 ns before the other session's failure-handling
  commits, 696 after them, 419 with these changes. Against release data
  nodes, one user thread: depth one 1 168 000 and 1 352 000 reads a
  second at 574 and 501 ns per read, depth two 1 788 000 at 548, depth
  four 2 613 000 and 2 548 000 at 544 and 550. Client CPU no longer
  grows with what is in flight, where it had gone from 682 to 776 ns
  between depths one and four, and a single thread now does 2.6
  million reads a second.

  **Unpacking a row by its present columns, 2026-09-24.** The same
  profile put `unpack_row` at 6.5%: it stepped through every bit of the
  packed row's mask, and found each present column by two searches,
  one over the record's fields and one over the table's columns. It now
  jumps over runs of absent columns with `trailing_zeros`, an absent
  column taking one bit, and the record and the table description each
  keep a table from column id to place, built when they are made, which
  also serves packing, the key codec and the text codec. `t9`'s two
  columns gain little from it; wide tables gain most.

  Large signals stay in the receive page and are read there, the page
  counted by an `Arc` (the C page's atomic) and sealed while held.
  Reading a table with a `VARBINARY(29000)` column filled to a given
  size, 10 000 rows, by reference against copying, client CPU per read:
  equal to 1 KB, 2 to 7% less from 2 to 16 KB, and at 29 KB within
  the noise: two runs each gave 5 077 and 5 529 ns copying, 5 546 and
  5 239 by reference, where single runs had seemed to show by
  reference 7% behind. Single five-second runs at these sizes spread
  by 5%, so a comparison takes two or more. Counters on the readers
  (`signal_reader::reader_stats`, printed by the bench with the page
  faults) show the trade: by reference saves the receive thread's copy
  of each row, and pays with the part of a row a read ends in, copied
  into the next page since a page someone holds is not written (13% of
  the bytes, 2.2 KB a read at 16 KB rows), and with `recv` writing into
  whichever page is free rather than into one page that stays in cache
  (150 ns more system time at 16 KB). No page is allocated after the
  first few dozen, and page faults are nil in both modes; reads average
  100 KB in both. Pages of 64 KB instead of 128 made both modes slower,
  twice the reads for large rows. The first release kept too few free
  pages and let them all go at once, which doubled system time at 29
  KB until fixed; free pages are now taken most recently sealed first.
  Signals of 256 words and up go by reference
  (`set_large_signal_words`). The limit, measured, 2026-09-23: at
  512-byte rows, a `ROW_DATA_REP` of about 138 words, copying and not
  copying gave the same at one thread and at four; at 1 KB rows, about
  266 words, not copying was ahead, 821 against 833 ns at one thread
  (every run), and at four threads 0.5% less CPU, 2% more rate and
  fewer page faults, the user threads' pages not growing to hold the
  rows. The best limit lies between those, and 256 is at its top; the
  spread of a page's release over threads that copying small signals
  avoids did not show at four threads at either size.
- Exit: integration groups `pk`, `uk`, `types`, `failure` pass; a 1-thread
  asynchronous PK read benchmark is within 2× of the reference API (the
  20 % target is Phase 7). Met as of 2026-09-23: the benchmark at
  parity on 2026-09-22, and the integration groups `connect`, `dict`,
  `pk`, `uk`, `types` and `failure` passing against the two-node
  cluster (chapter 08). Writing them found one protocol fault the
  tools had never reached: `COMMIT_REQ` and `ROLLBACK_REQ` carried
  our pointer for the transaction where the coordinator wants its own,
  so a commit or rollback with nothing left to send got no reply; every
  commit until then had ridden on a query's commit flag. The `failure`
  group is the takeover path seen live: a pending transaction at a
  restarted coordinator ended rolled back with 4010 and its retry at
  the survivor committed.

## Phase 6 — Our own names, and key operations completed (5–6 weeks)

Replanned 2026-10-08. What a key-operation user needs before the C API
fixes the surface, with the rename first: the code is 25 000 lines
today, and nothing has been published under the old names. Step 6.7,
the dissector, comes second, right after the rename: every later step
learns its protocol from the wire through it.

### 6.1 Our own names (1 week)

The rule (author, 2026-10-08; chapter 09): nothing is taken from RonDB,
names included. The wire stays identical: signal numbers, block
numbers, word layouts and error codes are the interface and do not
change. Every name we give a signal, a block, a signal's fields, a
dictionary property key, a pseudo-column or a module is our own and
says what the thing does. RonDB names appear nowhere in code or docs:
chapter 05 refers to signals by number and to RonDB by the part that
does a thing and by commit, never by file and line (the author,
2026-10-21), and code comments cite chapter 05's sections, not RonDB.

The style (author): new stems with the suffixes `_REQ` (request),
`_CONF` (confirm), `_REF` (refuse) and `_REP` (report); a signal that
would have no suffix gets `_ORD` for an order, to which nothing comes
back, or `_REP` for a report. Constants are `IC_SIG_<NAME>`, Rust types
CamelCase (`KeyOpReq`), blocks `IC_BLOCK_<NAME>`.

The names, by number, drafted and applied on 2026-10-08 (Q11, settled
2026-10-22: they stand; the author may still change any of them, which
is one more rename):

| Group | Number → our name |
|---|---|
| Membership | 3 `HEARTBEAT_REQ`, 1 `HEARTBEAT_CONF`, 2 `HEARTBEAT_REF`, 26 `NODE_LOST_REP`, 27 `NODE_LOST_DONE_REP`, 163 `NODE_JOINED_REP` |
| Coordinator records | 39, 37, 38 `COORD_ALLOC_REQ`/`_CONF`/`_REF`; 36, 34, 35 `COORD_FREE_REQ`/`_CONF`/`_REF` |
| Key operations | 12, 10, 11 `KEY_OP_REQ`/`_CONF`/`_REF`; 519, 520, 521 `UNIQUE_OP_REQ`/`_CONF`/`_REF`; 5 `ROW_DATA_REP`; 6 `KEY_DATA_ORD`; 4 `COLUMN_DATA_ORD` |
| Ending a transaction | 19, 17, 18 `COMMIT_REQ`/`_CONF`/`_REF`; 15, 13, 14 `ROLLBACK_REQ`/`_CONF`/`_REF`; 16 `TRANS_ABORTED_REP`; 469 `COMMIT_MARKER_FREE_ORD`; 8, 9 `TAKEOVER_CONF`/`_REF`; 980 `DEADLOCK_FOUND_REP` |
| Scans | 32 `SCAN_REQ`, 29 `SCAN_CONF`, 31 `SCAN_REF`, 28 `SCAN_MORE_REQ`, 33 `SCAN_ROW_KEY_REP` |
| Dictionary | 24, 190, 23 `TABLE_DESC_REQ`/`_CONF`/`_REF`; 193, 194 `LIST_OBJECTS_REQ`/`_CONF`; 606 `TABLE_CHANGED_REP`; 984, 985, 986 `COLLATION_DESC_REQ`/`_CONF`/`_REF` |
| Blocks (hex) | F5 `COORDINATOR`, F7 `LOCAL_OPS`, F9 `ROW_STORE`, F8 `HASH_INDEX`, 102 `ORDERED_INDEX`, F6 `DISTRIBUTION`, FA `DICTIONARY`, FB `START_CONTROL`, FC `MEMBERSHIP`, FD `FILE_IO`, FE `NODE_ADMIN`, FF `INDEX_BUILD`, 100 `UTILITY`, 101 `CHANGE_FEED`, 109 `JOIN`, 10A `LINK_ADMIN`, F4 `ARCHIVE`, 10B–111 `READ_WORKER_FIRST`…`_LAST`, 7FF `BUNDLE`, FA2 `NODE_WATCH`, FA3 `CONFIG_SERVICE`; 8000 is `IC_FIRST_USER_THREAD_BLOCK` |
| Configuration (parameter id) | 129 `timeout_check_period`, 130 `idle_transaction_limit`, 131 `lock_wait_limit`, 800 `scan_batch_bytes_total`, 801 `scan_batch_bytes`, 802 `scan_batch_rows`, 119 `api_heartbeat_ms`, 101 `replica_count`; every parameter `ic_apic` decodes has one, constants `IC_PARAM_*` |

Beyond signals and blocks the same holds, as built:
- **Crate and modules:** `ic_signals`, with `numbers`, `key_ops`,
  `coord_alloc`, `membership`, `table_props`, `table_desc`,
  `list_objects`, `table_change`, `prop_stream`, `column_header`,
  `bundle`, `blocks` and `header`.
- **Types:** `KeyOpReq`, `KeyOpConf`, `KeyOpRef`, `KeyOpFlags`,
  `KeyOpResult`, `TransCommitConf`, `TransEndRef`, `RollbackConf`,
  `TakeoverConf`, `TakeoverRef`, `TransAbortedRep`, `RowDataRep`,
  `CoordAllocReq`/`Conf`/`Ref`, `CoordFreeReq`/`Conf`/`Ref`,
  `HeartbeatReq`/`Conf`/`Ref`, `NodeLostRep`, `NodeLostDoneRep`,
  `TableDescReq`/`Conf`/`Ref`, `ListObjectsReq`/`Conf`,
  `TableChangedRep`, `BundlePart`, `TableProps`, `ColumnProps`,
  `HashMapProps`, `FragmentState`; in `ic_apid` `CoordRecord`; in
  `ic_port` the error table's `ErrorEntry` and `ErrorClass`.
- **Fields** by meaning: `coord_ptr` (the coordinator's record),
  `client_ptr` (our pointer for it), `query_ref`, `flags_word`,
  `info_word`, `trans_id_lo` and `trans_id_hi`, `caller_data` and
  `caller_ref`; a table's and a column's properties likewise
  (`column_count`, `key_column_count`, `type_code`, `array_kind`, ...).
- **Constants:** dictionary keys `IC_TP_*`, column types `IC_TYPE_*`
  (the names the C header already used), kinds of array, object and
  fragment `IC_ARRAY_KIND_*`, `IC_OBJECT_KIND_*`, `IC_FRAGMENT_KIND_*`,
  configuration parameters `IC_PARAM_*` with snake_case display names,
  which `ic_config_dump` prints. `ic_desc` prints labels of our own.

What stays is what travels on the wire (author, 2026-10-08): numbers,
word layouts, error codes, configuration parameter ids and section
types, the management protocol's text, the handshake's strings, and
the stored names we look up (the counter table `sys/def/SYSTAB_0`, the
hidden key column `$PK`). SQL names an application writes (collations,
`AUTO_INCREMENT`, partition-balance options) are MySQL's language and
are used as they are. "RonDB" and "NDB" name what we interoperate with.
The C code is not touched: it is iClaustron's old code, reference
only, never built.

Citations: the code's comments cite chapter 05, and chapter 05 §17
holds, module by module, the facts the code relies on. RonDB's files
and lines change from time to time, so no doc cites them (the author,
2026-10-21).

`cargo xtask names` (`xtask/src/names.rs`) reads, when it runs, the
names of signals, blocks, signal layouts, dictionary keys,
configuration constants and parameters, the reference API's classes
and the tree's programs from a RonDB tree given by `IC_RONDB_TREE`, and
finds none of them in `crates/`, `tools/`, `xtask/`, `include/`, `doc/`
or `README.md`; words that are ordinary English or Rust, or travel on
the wire, are listed with reasons in `xtask/names-allow.txt`. The list
of RonDB names is never stored here.

- Exit: `cargo xtask names` is clean; every unit test and integration
  group passes unchanged; a traffic capture taken before the rename
  replays byte for byte after it.

The wire check, as made (2026-10-09): the same thirteen tool runs
(`ic_desc`; inserts, an update, a write, reads, deletes and a read of a
deleted row with `ic_write` and `ic_read`; a read through a unique
index; a ten-row `ic_trans`) were captured from a build of `a9b9d19`,
before the rename, and of `3464a98`, after it, and compared with the
dissector's help, run by run and link by link. What the API sent
matched in every run: the management session's lines, the handshake,
and 111 signals (table descriptions, object lists, coordinator records
taken and freed, key operations, a unique-index operation, commit
marker frees) with their headers, data and sections, and every kind of
heartbeat. Masked, as differing from run to run whatever the code: the
API node id, signal ids, checksums, transaction ids, the coordinator's
records and the instance of the receiving block. Not covered, as these
tools do not send them: `COMMIT_REQ` and `ROLLBACK_REQ` on their own,
the short form's `KEY_DATA_ORD` and `COLUMN_DATA_ORD`, and a fragmented
send. The scripts are kept outside the tree (`target/rename/`).

### 6.2 Tables with BLOB columns (2 days)

- BLOB, TEXT, JSON and GEOMETRY are all blob columns in the dictionary:
  the row holds a head and the first bytes, and the rest lives in rows
  of a parts table that the client keeps, not the data node. A delete
  by our client would remove the row and leave its parts behind for
  good.
- Until BLOBs are built (later), a delete by primary or unique key
  on a table with any blob column is refused before it is sent
  (`IC_ERROR_NOT_SUPPORTED`, with a text of its own saying why). Reads,
  inserts, updates and writes that leave the blob columns out stay
  allowed: a new row's blob is NULL, and an update leaves an existing
  one as it was.
- Exit: integration group `blob_guard` on a table with a TEXT column:
  the delete is refused; insert, update and read work, and MySQL reads
  the rows; a write over a row whose TEXT holds parts leaves the TEXT
  readable through MySQL.

As built (2026-10-09; `blob_guard` and `uk` pass): `ColumnProps::is_blob` (BLOB
and TEXT, types 20 and 21) is the one test, which records use too;
`TableDef::has_blob_columns` is worked out once when the table is
bound. A delete is refused with `IC_ERROR_DELETE_WITH_BLOBS` (7153) in
`key_op::write_key` and when a delete is defined on a transaction, by
primary key or through a unique index, before anything is packed. The
group `blob_guard` checks that BLOB, TEXT, JSON and GEOMETRY columns
all read as blobs and stay out of the default record; that the three
ways of deleting are refused and the rows, a 5000-byte TEXT among
them, are still there; and that an insert, an update, a read, and a
write and an update over a row whose 9000-byte TEXT is in parts leave
the TEXT as MySQL wrote it.

### 6.3 A reply that never comes: 4012 (3 days)

- Today a transaction whose reply never comes while its link stays up
  waits forever and keeps its coordinator record. The reference gives
  up after a time and reports 4012, outcome unknown; so will we.
- The time is the larger of 120 s and, over the data nodes in the
  configuration, the largest `timeout_check_period` (parameter 129) +
  `lock_wait_limit` (131) (chapter 05 §6.9). `ic_apic`
  decodes both parameters; `GlobalOptions` may override (tests use a
  second). Since 2026-10-22 the wait is six minutes, fixed, which the
  options may only shorten (§11.3).
- A transaction notes when it last sent with replies outstanding.
  `poll` reads the clock once and walks the transactions with replies
  outstanding at most once a second.
- On expiry the transaction fails with 4012, class unknown result; each
  of its sent queries not yet complete completes with 4012, through its
  callback or the executed list; its coordinator record is lost, never
  reused, and freed with `COORD_FREE_REQ`, which also makes the
  coordinator clean up; a reply that comes late is dropped by the
  transaction id check, as today. Synchronous waits already time out.
- The same timer catches a request train the coordinator dropped for
  lack of room, to which it sends no reply (6.6), and later a scan
  (phase 8).
- Exit: a unit test with an injected clock; integration group
  `timeout`: a data node stopped with SIGSTOP, its link up, a timeout
  of one second, the transaction ends with 4012 before the heartbeats
  fail the node; after SIGCONT the next transaction works.

As built (2026-10-09; `timeout` and the whole suite pass): `ic_apic` decodes parameters
129 and 131 into `DataNodeConfig`, and `ClusterConfig::reply_wait_ms`
gave the wait; `GlobalOptions::reply_wait_ms` overrode it when not
zero, and `ApidGlobal::reply_wait_ms` says which applies. Since
2026-10-22 the wait is six minutes, fixed, and the option may only
shorten it (§11.3). A send reads
the clock once and notes it on every transaction it sends for. A poll
reads the clock once, after the replies it took, and at most once a
second walks the transactions in flight
(`ApidConnection::expire_transactions`). One that waits for a reply (a
query sent and not complete, or a commit or rollback asked) longer than
the wait since it last sent ends rolled back with 4012, its class
unknown result, as a lost link's transaction ends rolled back with the
link's error; its queries fail with 4012; its record is lost and freed
with `COORD_FREE_REQ`, whose answer is taken quietly. A record is freed
once at most, and only one the coordinator confirmed: the first run
freed the timed-out record again when the connection let go of its
records, and the debug data node holding it stopped with error 2343
(chapter 05 §17.10), so the group now checks that the node outlives
the connection. RonDB answered the same day with release ids:
every allocate now carries a random id per record, never zero, and the
record's free carries it again (chapter 05 §6.1), so a stale free can no
longer free a record the coordinator has handed on. One already ended
that waits only for its reads' rows fails those queries alone. The
one-shot calls of `key_op` keep their own ten-second wait. Unit tests:
the wait from the configuration, the once-a-second pacing, and which
transactions count as waiting, with the clock given. The group
`timeout` finds the node's process by the port it listens on (`lsof`)
and needs `IC_TEST_NDB_MGM` set, as the `failure` group does.

### 6.4 latin1: moved to phase 8

Moved by the author, 2026-10-08: character sets wait until later in the
process. They are now step 8.6, and come from the data nodes rather than
from a module written here. Until then a key with a character column
works in any character set and is placed round robin, which costs a hop,
not a wrong answer.

### 6.5 Unique keys done properly (1.5 weeks)

From reading the reference (chapter 05 §6.8), most important first:
1. **NULL in a unique key (a bug).** A row with NULL in an indexed
   column is not in the index, so a lookup with NULL finds nothing.
   Today we send whatever bytes lie under the NULL and can find the row
   whose value happens to equal them. Refused before sending (the
   reference's code is 4316).
2. **Placement.** A transaction whose first operation goes through a
   unique index is placed by the index's own table: its columns hashed
   in the index's order, as the coordinator does, through the index's
   hash map and replica data (the index inherits read backup and full
   replication from its table; a character column falls back to round
   robin until 8.6). `IndexDef` gets them at bind, the hint
   takes an index, and `key_op` stops starting such transactions
   anywhere.
3. A committed read through an index sets the request's "read
   committed base" bit (bit 20), which lets the index read and the row
   read go to a backup replica of a read-backup table; the lock is
   still held to commit, as now.
4. A simple read through an index holds its shared lock to commit, the
   coordinator not allowing the simple flag on one: documented on
   `ReadKind::Simple`.
5. The refusal's error data is kept: for 893, a duplicate key, it names
   the index. Today it is dropped.
6. The index's state is checked at bind: an index that is not online is
   refused. The reference does not check, and a lookup through an
   offline index silently finds nothing.
7. A 241 or 284 on an index operation invalidates the index in the
   cache, as one on a table does.
8. Our rules (Q12, settled 2026-10-22): an update through an
   index whose attribute record holds an indexed column is refused (the
   reference takes indexed columns from the key row, so it cannot change
   them either); a write through an index stays refused (the reference
   lets it act as an update; not seen live).
9. Chapter 05 §6.8 corrected: the coordinator never sends
   `UNIQUE_OP_CONF`; the confirmation comes as `KEY_OP_CONF`.
- Exit: the `uk` group grown to cover a nullable unique key and a NULL
  lookup; a key of several columns in an order other than the table's;
  CHAR and VARCHAR keys, placed round robin until 8.6; 893 on an insert by primary key and on
  an update through the index; locked, exclusive and no-wait reads
  through an index against a conflicting lock; primary and unique key
  operations in one transaction, and 500 unique key operations in one
  batch; 626 with abort on error; an index dropped and made again while
  bound; the refusals; placement, seen as the node the index read ran on.

The deferred unique check (bit 17) waits for an application that asks
for it.

As built (2026-10-09; the `uk` group and the whole suite pass), item by item:
1. `row_codec::index_key_info_into` refuses a NULL indexed column with
   4316 (`IC_NDB_ERROR_NULL_KEY`) before anything is packed.
2. `IndexDef` keeps the index's own table (`as_table`), with its
   replica data and its hash map, fetched at bind as a table's is;
   `hash::index_partition_of` hashes the key a unique request carries
   over that table, and `ApidConnection::hint_for_unique_key` gives the
   partition, built in the connection's key buffer. A character column
   gives no partition, so such a transaction goes to the next node in
   turn. `key_op::read_unique_committed` starts where the hint says.
3. A committed read through an index sets bit 20 (`committed_base`).
4. `ReadKind::Simple` and `ReadKind::Committed` say what they do
   through an index.
5. `ApidQuery::error_data` keeps what a refusal says beyond its code,
   and `Transaction::error_data` what an abort report does: seen live,
   an 893 on an operation that aborts on error comes in the report.
6. An index whose description gives a state other than online (4) is
   refused at bind with `IC_ERROR_INDEX_NOT_ONLINE` (7154).
7. A 241 or 284 lets go of the query's index, or its table when it has
   none (`ApidConnection::index_changed`, `table_changed`).
8. An update through an index whose values hold an indexed column is
   refused with `IC_ERROR_INDEXED_COLUMN_UPDATE` (7155); an insert or
   write through one stays refused.
9. Chapter 05 §6.8 corrected.

The group `uk` gains a table `uk2` and eight tests for the exit above.
The dissector names bit 20.

### 6.6 Every row size can be written (1.5 weeks)

Today nothing above one 32 KB message can be sent (`header.rs`), while
a row may be 72 000 bytes. From reading (chapter 05 §16.1):
- A request is split when its sections together exceed 8 040 words,
  and each fragment then carries up to 8 040 words, the most a 32 KB
  message holds with room for its header. A fragment carries whole
  sections and may begin the next.
- The cut granularity is not the fragment size. A 26.10 data node keeps
  a section in segments of 60 words and checks that every piece of a
  section but the last ends on a segment boundary; a release data node
  that gets a ragged piece keeps a corrupt section without a word. So a
  section that begins part-way into a fragment is cut after a multiple
  of 60 words (at least 60). The encoder takes the segment size from
  one constant: any multiple of 60 satisfies 26.10, and a RonDB with
  larger segments is a change of that constant.
- Fragments before the last carry only their section numbers and the
  fragment id; the last carries the signal's data, its section numbers
  and the fragment id. A data node takes data words plus sections up to
  25 in one signal.
- Fragment ids count per sender block, from 1, skipping 0; a train
  stays together on its link, which staging already gives.
- A row is at most 18 000 words, of which the fixed in-memory part
  4 070, the variable part 8 008 and the disk part 7 770: about 48 KB
  without disk columns. From 2026-10 (the author, 2026-10-12): the
  variable parts of the in-memory and of the disk columns 8 158 words
  each, the fixed part and the row as before. A key is at most 1 023 words, column data under
  32 768 words.
- A coordinator without room to put a train together drops it and
  answers nothing, which 6.3's timer catches.
- Disk columns are in scope (author, 2026-10-08): the development
  cluster gets a log file group and a tablespace (`doc/dev-cluster.md`),
  and the `types` group a table with disk columns, read and written by
  primary and by unique key.

Changes:
- `header.rs`: an encoder that splits as above, returning the train's
  length and where its last fragment lies, `out` cut back on error;
  the 32 KB check per message and the 25-word check.
- `apid_conn.rs`: `Staged` knows its last fragment, the send writes the
  flags into the last fragment and recomputes only its checksum when
  checksums are on, `stage_signal` and the queued path use the encoder,
  and the connection counts fragment ids.
- `build_sections` refuses a key above 1 023 words and column data of
  32 768 words or more before sending, so that no data node ever sees a
  request it takes for a malformed one.
- `fragments.rs`: the signal's data taken from the last fragment, where
  we put it (the data nodes put it in every fragment), so that our own
  sender's trains reassemble in a loopback test.
- Exit: unit tests at each boundary: one signal at 8 040 words of
  sections; two fragments; two against three at 16 020 and 16 021 words
  with a one-word key, and at 15 000 and 15 001 with a 1 023-word key;
  a head piece that is not a multiple of 60; with checksums and signal
  ids on. Integration group `big_rows`: the largest in-memory row, and
  on a table with disk columns a row near 72 000 bytes, written and
  read back by primary and by unique key and checked through MySQL; a
  fragmented request between plain ones in one batch, two in one
  batch, one rolled back before it was sent.

As built (2026-10-13; the `big_rows` group passes), item by item:
1. `header::encode_train` splits as above and returns a `Train`: its
   length, its number of messages, where the last message and the
   signal's data lie; `out` is cut back on error. `encode` refuses data
   and sections over 25 together. Segment and fragment sizes are
   `IC_SECTION_SEGMENT_WORDS` and `IC_FRAGMENT_SECTION_WORDS`.
2. `Staged` has `last_at` and `data_at`; `patch_staged` writes the
   flags there and computes the last message's checksum again.
   `stage_signal` and `queue_signal_for_generation` use the encoder, and
   the connection counts fragment ids from 1, skipping 0, advanced only
   by a train. The two direct sends (`send_for_generation`,
   `NodeConnection::send_signal`) carry control and dictionary
   signals, never a key request, and stay whole.
3. `build_sections` refuses a key above 1 023 words with
   `IC_ERROR_KEY_TOO_LONG` (7156, new) and column data of 32 768 words
   or more with `IC_ERROR_RECORD_SIZE_TOO_BIG` (7077).
4. `fragments` takes the joined data from the last fragment; a unit
   test joins a train of our own encoder's.
5. Unit tests at every boundary of the exit, with checksums and signal
   ids, and the patch of a staged train.
6. The disk columns' exit is met by the `big_rows` group rather than
   `types`. Its tables fill each part of a row exactly, at the limits
   of 2026-10 (chapter 05 §13): `big_mem` the fixed and the in-memory
   variable part, about 48 KB; `big_disk` both variable parts, 65 486
   bytes, next to the 65 535 a MySQL server allows. A row past that,
   up to 72 000 bytes, needs the inline parts of blob columns, which
   iClaustron neither reads nor writes yet; the encoder's
   unit tests cover the largest row. Tests: each table by primary and
   unique key, shrunk and grown back by an update; a byte more in any
   part refused by the data nodes; rows MySQL wrote read whole; trains
   and whole requests in one batch; a train rolled back unsent. The
   group makes the log file group `ic_it_lg` and tablespace `ic_it_ts`
   when the cluster has none, and keeps them. First run, on the
   earlier limits: a full in-memory variable part stopped both data
   nodes in TUP's allocator, a RonDB bug mended with the new limits;
   the trains had arrived and been joined.
7. Chapter 05 §16.1 folded into §2.2 and §13; §2's 7 400-word "limit"
   corrected.

### 6.7 The wire made readable: a Wireshark dissector (2 weeks, second in order)

Decided by the author, 2026-10-08: protocols are developed mainly by
listening to the network, not by reading the reference's source. A
dissector of our own turns what a capture holds into text a person
reads, in our names.

- **What it decodes:**
  - the management protocol (port 1186 by default): requests and
    replies line by line, and the configuration blob's header;
  - the signal protocol, recognised by its handshake (the `ndbd` lines
    and the node-id hello) on whatever port a data node was given: the
    three header words, the byte-order and fragment bits, the signal id
    and checksum when the link has them, the data words and the
    sections; bundled signals (block 0x7FF) taken apart;
  - each signal by number with our name, and the fields we know by
    meaning (the coordinator's record, our query's id, the flags word
    bit by bit, the transaction id, the row data); a signal we have no
    name for is shown as its number and words.
- **Where:** not in this repository (author, 2026-10-08). The
  dissector is written in C, as Wireshark's own dissectors are, in a
  Wireshark source tree of its own beside this one, under Wireshark's
  licence, and Wireshark is built from that tree. Its tables of signal
  and block names use our names, kept in step with `ic_signals` by hand,
  since chapter 05 quotes what it prints. Its protocol filter name is
  `ndb`.
- **How it is used:** a capture on the loopback device of the
  development cluster (`tcpdump -i lo0 -w run.pcapng` on the Mac, `-i
  lo` on Linux) while the reference API, a MySQL server or our own tools
  do the operation; then `tshark -r run.pcapng -O ndb` for text
  that can be compared and quoted. A fact learned this way goes into
  chapter 05 with the name of the capture it came from; small captures
  are kept under `doc/rust/captures/`. What the wire does not show, the
  author is asked; the reference's source is read only to settle what
  neither shows.
- **With chapter 08's captured-traffic tests:** `tools/ic_capture` reads
  such capture files and writes the replay vectors from them, instead
  of being a proxy of its own.
- Exit: a capture of `ic_bench` and one of the reference's benchmark
  against the development cluster, decoded with every signal named and
  every known field shown; the rename's byte-for-byte check (6.1) made
  with it, our tools from before and after the rename sending the same
  bytes.

As built, first version (2026-10-08, not yet compiled): the tree is
`/Users/mikael/github/wireshark`, branch `ndb-dissector`, and the
dissector `epan/dissectors/packet-ndb.c`. It decodes text lines on both
kinds of connection, a signal link found by its first line, and from
each side's hello the messages, reassembled across TCP segments: the
three header words bit by bit, signal id, data, sections and checksum
(checked); bundles taken apart; fragments shown with their fragment id
but not yet put together. Fields are named for the key operation,
transaction, takeover, heartbeat (with the data node's state),
coordinator record, table description, object list and collation
signals, and column data is taken apart header by header (id, size,
value; reading every column, columns by bitmap, the packed row that
comes back); the others show their words. Still to come: putting
fragments together, the scan signals' fields, the table description's
properties, and the management protocol's configuration blob.

First capture (2026-10-09, the development cluster, 51,682 frames): the
messages start on each side right after its hello, and the first byte
of a message is text whenever the link carries signal ids and checksums
(0x34 is `4`). So the dissector ends a side's text at its hello: a line
of numbers after the client asked for a link (`ndbd …` toward a data
node, `transporter connect` toward the management server). A capture
that misses the hello falls back to the first line holding bytes that
are not text. Framed this way, all 46 directions of the capture's 23
links, 26,587 messages, frame without a gap and every checksum holds.
Data node to data node links carry the link instance in the hello's
fourth number (`2 1 1 0` to `2 1 1 4` for the five links from node 2
to node 1); both data nodes link to the management server (node 3)
through port 1186 with `transporter connect`.

Fragments put together (2026-10-14). On the first pass each fragment's
pieces are appended to the section their number names, in a train kept
per link direction by sender block and fragment id; at the last
fragment the joined signal is made as a whole message, the last
fragment's data and the joined sections, shown as a data source of its
own and decoded as any whole signal, with the frames its fragments came
in (`ndb.train.fragments`, `ndb.train.frame`). Earlier fragments link
to the frame that joins them (`ndb.joined_in`); one whose train began
before the capture is flagged (`ndb.fragment.unjoined`). Seen live on a
capture of the `big_rows` group: all 30 trains joined, none left over:
9 `KEY_OP_REQ` and 2 `UNIQUE_OP_REQ` of ours, of two and three
fragments, the largest 16 394 words with every column decoded; and 19
`ROW_DATA_REP` from a debug data node, in pieces of 120 words, up to
136 fragments, each row what the request before it wrote. The long
`ROW_DATA_REP`'s fourth data word, the row's length, is now shown as
such (`ndb.row_len`) rather than read as a column.

Exit for the phase: the groups `connect`, `dict`, `pk`, `uk`, `types`,
`failure`, `blob_guard`, `timeout` and `big_rows` pass, `cargo xtask
names` is clean, and the dissector decodes every signal phase 6 sends.

## Phase 7 — C API, documentation, examples, release 0.1 (3–4 weeks)

- **The header from what was built.** Chapter 04 first. The Phase 0
  header (`include/iclaustron/ic_apid.h`) was written before the code
  and differs from it: queries and transactions live in the connection
  and are named by id, a query owns its rows, hints are values, and
  neither the interpreter nor scans are in 0.1. Rows in C (Q10,
  recommended): the query owns its rows and C gets pointers to them,
  `ic_apid_query_key_row(query, &len)` and
  `ic_apid_query_attr_row(query, &len)`, valid until the query is
  freed; no copy, and no pointer into the caller's memory. That replaces
  chapter 04's "row buffers are the caller's memory".
- **`ic_capi`**: one exported function per public method; opaque
  handles; `catch_unwind` on every entry (`IC_ERROR_INTERNAL_PANIC`, the
  connection then unusable); errors as an `int` and the error object
  (code, category, our text); a C callback, a function pointer and a
  `void*`, through one trampoline beside the Rust callback; the header
  generated by cbindgen and checked in, `cargo xtask header` diffing it;
  shared and static libraries, a `pkg-config` file, `cargo xtask
  install`.
- **Documentation**: every C function documented in the header: what it
  does, who owns what, how long a returned pointer lives, which thread
  may call it, its errors. `cargo doc` for the Rust crates with a guide
  at the crate level. A user guide, `doc/user-guide.md`: connecting,
  records, queries and transactions, the asynchronous and synchronous
  styles, callbacks, errors and when to retry (temporary errors, 4012's
  unknown outcome), node failure, and the limits of 0.1 (keys with
  character columns placed round robin,
  deletes refused on tables with blob columns, no TLS, the user-thread
  limit). Per-crate `MODULE.md`.
- **Examples in Rust and in C**, the same programs in both: describe a
  table; read, insert, update and delete by primary key, synchronously;
  an asynchronous pipeline with callbacks; read and update by unique
  key; a transaction retried after a temporary error. Rust in
  `examples/rust` as cargo examples, C in `examples/c` with a Makefile
  and the one-line `cc` command; each runs against the development
  cluster (`doc/dev-cluster.md`).
- Kept from the earlier phase 7: the performance pass (allocation,
  adaptive send, receive thread count); measuring the key hash against
  the C; raising the user threads per process from 256 to 4 711, which
  the synchronous style with a connection per thread needs, and lifting
  the limit of four management servers with it. Before the limit passes
  4 096, the transaction id must carry bit 12 of the block index in bit
  38 and bit 12 of the node id in bit 39, as the reference does
  (chapter 05 §17.12); ours keeps 12 bits of each, so two threads would
  make the same ids (found 2026-10-08).
- Moved to phase 10, and later since 2026-10-20: the C++ header and the
  smoke bindings in other languages (Q6), which were in this phase
  before.
- Exit: the 0.1 success criteria of chapter 01, as revised 2026-10-08.

As built, the header and `ic_capi` (2026-10-14; `cargo xtask check`
and `header` pass, the header compiles as C and as C++, the `c_api`
group passes, and `cargo xtask install` installs a library pkg-config
finds):
1. Chapter 04 rewritten from what was built, Rust and C. Q3, Q4, Q7,
   Q9 and Q10 applied as recommended (chapter 10).
2. `ic_apid` gained what the C ABI needs: `ApidGlobal::connect`
   (connectstring to running global, `GlobalOptions::mgm_timeout_ms`),
   `QueryId::from_u32` and `TransId::{as_u32, from_u32}`, a `binding`
   word in the read and write arguments for a binding's trampoline,
   and `ApidConnection::set_unusable`. `bind-address=` is now applied:
   the management and data node sockets bind to it before they connect
   (`MgmClient::connect_from`, `NodeConnection::connect_to_port_from`).
   New errors 7157 `IC_ERROR_NULL_POINTER` and 7158 `IC_ERROR_BAD_TEXT`.
3. `ic_capi`: about seventy `ic_*` functions over opaque handles and
   `u32` ids, `catch_unwind` on every entry, a connection marked
   unusable after a panic, C callbacks through one trampoline, rows
   owned by the query and given to C as pointers.
4. The header generated by cbindgen and checked in, replacing the Phase
   0 one; `cargo xtask header` diffs it.
5. The library named `libiclaustron`, with a soname carrying the major
   version, `iclaustron.pc`, and `cargo xtask install [prefix]`.
6. The `c_api` integration group: insert, a read whose callback reads
   the row from inside, a unique-key read, update, delete and a
   refused second insert, all through the C functions; stale ids and
   bad text refused. `cargo xtask test-integration` runs it with the
   `ic_apid` groups.

As built, the examples (2026-10-14; both languages run as meant and
print the same lines, the C ones compiled with `-Wall -Wextra` without
a warning; the pipeline at 21 000 rows a second in Rust from a debug
build, 26 600 in C on the release library): five
programs in Rust and in C, `examples/README.md`, on a table
`examples/setup.sql` makes (`ic_ex.t1`: an INT UNSIGNED key, a nullable
INT, a latin1 VARCHAR and a unique INT). `describe` prints a table's
fields and a default record's layout; `key_ops` inserts, reads, updates
and deletes by primary key with the synchronous calls, a refused second
insert included; `pipeline` writes rows with a number of transactions
in flight, each query's callback closing its transaction and starting
the next write; `unique` reads and updates through the unique index;
`retry` holds a row with an exclusive read so that an update waits out
the lock wait limit and ends with 266, then lets it go and tries the
update again. Rust: the package `ic_examples` (`examples/rust`), its
library the shared helpers, the programs cargo examples; C: one file
each with `t1.h`, the row as a C struct, a Makefile building against
the installed library or the tree's own build, and `compile_flags.txt`
for an editor. `ic_field_type_name` added to the C API for `describe`;
`cargo xtask style` now checks `examples/` too.

As built, the user guide (2026-10-14): `doc/user-guide.md` covers
what a program needs, connecting, tables, indexes and records with how
each type is kept in a row, queries and transactions, the synchronous
and asynchronous styles, callbacks, errors with a table of those to
know and when to try again, node failure, performance and the limits
of 0.1, quoting the examples in both languages. `ic_apid`'s crate docs
gained a "Using it" section with an example `cargo test` compiles; the
README points to the guide. Found while writing it: 4012 and the other
unknown outcomes are temporary, as NDB classes them; chapter 04 and the
header said otherwise, and now say that a write is tried again only
once it is known not to have committed. Brought up to date with phases
8 and 9 on 2026-10-20: index scans in section 5, programs (section 6)
and AUTO_INCREMENT with tables without a primary key (section 7), the
new options and errors, and what is not done yet.

The header reviewed (2026-10-14): an overview at its top gives the
rules every function keeps (results and error codes, handles and who
frees them, ids, rows owned by queries and their alignment, strings,
structs with a size, threads, panics, what a "Safety" paragraph is);
every function that can fail names the errors particular to it, with
where it blocks, what it hands over and how long that lives; the
error codes a program checks are defines of their own
(`IC_ERROR_NO_SUCH_TABLE`, `IC_ERROR_TRANSACTION_ACTIVE`,
`IC_NDB_ERROR_LOCK_TIMEOUT` and so on), each checked against the
library's by a unit test.

As built, the user-thread limit (2026-10-14; `cargo xtask check` and
the `pk` group pass): a process may have 4 711 connections, as many as RonDB lets an
API node have (`IC_MAX_THREAD_CONNECTIONS`, checked at compile time
against the block numbers and the transaction id's room). A
transaction id now carries bit 12 of the block index in bit 38 and of
the node id in bit 39, as the reference does, so threads 4 096 apart,
and nodes 4 096 apart, make different ids; a unit test checks every
thread index up to the limit, and the `pk` group gains a test that
takes every user thread, is refused one more with 7139, and writes and
reads from threads 4 096 apart and from the last. The connectstring
takes any number of management servers, not four.

The performance pass, the method (2026-10-14). The September baseline
cannot be run against today's data nodes, which want a release id in
`COORD_ALLOC_REQ` that it does not send, so the yardstick is the
reference API on the same cluster, as the 0.1 criterion puts it: read
throughput within 20% of the reference's, asynchronous, a connection
per thread, 8 threads. `tools/perf_pass.sh` runs it all against one
release-built cluster into one log: `ic_hashbench` against
`xxh3_bench.c`, the data nodes' own xxHash, at keys of 4 to 1 024
bytes, whose checks must agree; `ic_bench` reads at 1 and 8 threads,
8 with `--force` and with two receive threads, and updates; `ic_bench`
built with `count-allocs`, allocations per operation; and
the reference's benchmark at eight threads, 400 one-read transactions
in flight each, like for like with the 8-thread run.

The first run (2026-10-14, the author's Mac, two release data nodes,
100 000 keys, 10 s each):
- **The key hash.** XXH3 agrees with the data nodes' xxHash at every
  size, 20 million keys each; up to 240 bytes it is level with it,
  2.4 to 10 ns either way (16 and 32 bytes half a nanosecond slower,
  4 and 8 faster); at 1 024 bytes 59 ns against 20, the C's vector
  path against our scalar one, as foreseen. Distribution keys are
  short; the vector path is not needed for 0.1. MD5, for older tables,
  130 ns per 64-byte block.
- **Throughput and CPU.** One thread: 2 011 000 reads a second at 497
  ns of client CPU each. Eight: 6 098 000, 631 ns. Eight with
  `--force`: 5 560 000, 686 ns, so the adaptive send pays its way. Eight
  with two receive threads: 5 958 000, 760 ns, so one is right with two
  data nodes here. Updates, one thread: 467 000 at 850 ns.
- **The reference.** Its benchmark, eight threads, 400 in flight each:
  2 565 000 reads a second, against our 6 098 000. Its rounds of 400 are
  sent and waited for whole where ours overlap two batches of 200, so
  the like-for-like number is ours at `--batch 400 --depth 1`, added to
  the script with the reference's CPU.
- **Allocations.** 5 per 1 000 reads and 6 per 1 000 updates, one per
  batch: the benchmark's own list of a batch's transactions, now kept
  per slot. The library's path allocates nothing per operation.

The second run (2026-10-14, the same machine and cluster), with the
like-for-like run and the reference's CPU:
- **Like for like.** Ours at eight threads in rounds of 400, sent and
  waited for as the reference's benchmark does (`--batch 400 --depth
  1`): 5 617 000 reads a second at 598 ns of client CPU each. The
  reference's: 2 639 000, with 60.8 s of CPU over its 15 s of reads,
  about 1 500 ns each. Twice
  the reads for about two fifths of the CPU per read; each side used
  some 3.8 cores. The 0.1 criterion, within 20% of the reference, is
  met with room to spare.
- **Adaptive send.** `--force` at eight threads was 5% faster this time
  and 9% slower the first: within what two runs on one machine resolve.
  The adaptive send stays the default, for the same CPU and 4 socket
  writes per 1 000 reads against 7.
- **Receive threads.** Two at eight user threads: 5 277 000 at 807 ns,
  worse in both runs, by 5 to 12% in rate and 20 to 28% in CPU. One
  receive thread is right with two data nodes.
- **Allocations.** 6 391 over a run of 20 million reads, 5 969 over 4.8
  million updates: setup alone, none per operation.
- **The key hash.** As in the first run.

Nothing the pass found called for a change to the library.

The 0.1 criteria (chapter 01), where each stands (2026-10-14):

| Criterion | Evidence | Stands |
|---|---|---|
| Connects, takes a node id, heartbeats, survives a data node restart | `connect` and `failure` groups | met |
| ... and a management server restart | `failure_a_management_server_gone_for_a_while_is_found_again`, new: a data node restarts and the management server is gone meanwhile, paused, or restarted by `IC_TEST_MGM_RESTART`; work goes on, and our node links to the data node again only by finding the management server again. (First tried with the management client restarting the server: under MTR it exits and is not started again.) | met |
| Describes any MySQL table as the reference's tool does | `tools/desc_compare.sh`: every column type, a unique and an ordered index, the reference's tool and `ic_desc` diffed with our labels mapped onto theirs. Every fact agreed but collation names, shown by number, and blob columns' sizes, version and parts table, not shown; `ic_desc` now asks the data nodes for collation names and prints the blob details (inline size, part size and stripe from precision, scale and length), and the two agree on every line | met |
| Primary and unique key operations, commit and rollback, from Rust and C, checked through MySQL | `pk`, `uk`, `c_api` groups | met |
| A node killed mid-transaction: a temporary error, retried elsewhere | `failure_a_stopped_coordinator_fails_the_transaction_and_a_retry_commits` | met |
| Every row size; 4012; blob deletes refused; unique keys refuse NULL and are placed by the index | `big_rows`, `timeout`, `blob_guard`, `uk` groups | met |
| `cargo xtask names` finds no RonDB name | the run of 2026-10-14, after naming the reference's programs in our own words | met |
| Read throughput within 20% of the reference, 8 threads | the performance pass: twice the reference's | met |
| Libraries, documented header, user guide, examples in Rust and C | `ic_capi`, the header review, `doc/user-guide.md`, `examples/` | met |

The full integration run (2026-10-15): every group passed. It ran on a
release cluster with 100 MB of data memory on each data node, and with
the restore of rows longer than a page mended (chapter 05 §13).

## Phase 8 — 0.2: the executor, scans and character sets (8–9 weeks)

### 8.1 The executor (2 weeks)

The architecture page (sections 3 and 4) proposes it. A scan can only
be shown to fit it once it exists, so it comes first:
- the inbox's second list, for requests from application threads, under
  the mutex, condition and waiting flag the signal pages use; a
  `Submitter`, a handle that can be cloned; `submit` bounded, answering
  busy or blocking;
- the loop: replies first, completions delivered (a slot and a wake-up,
  a callback on the executor, later a Rust waker), requests admitted up
  to the in-flight limit, one send per node;
- deadlines checked at admission; node failure completes requests with
  their error;
- the blocking façade (form B) for key operations, and its C ABI;
- measured with `ic_bench` through executors against threads with
  connections of their own, and against `ic_model`'s prediction
  (chapter 12).

**As built (2026-10-15).** Every item above; `cargo xtask check`, the
`executor_` integration group and the C API's executor test pass.

- `thread_conn.rs`: the inbox's request list, bounded (`queue`, 4 000
  by default), taken whole in the same lock as the pages; a request
  wakes the executor only if it sleeps willing to take one, so an
  executor at its in-flight limit sleeps for replies alone; a full list
  refuses with `IC_ERROR_EXECUTOR_BUSY` (7159) or waits for room on a
  second condition; `close_requests` for stopping
  (`IC_ERROR_EXECUTOR_STOPPED`, 7160).
- `executor.rs`: `Executor` (a user thread with a connection of its
  own), `Submitter`, `OpShape` (a table or unique index and the records
  of an operation's rows, made once), `KeyOp`, `Request` (a transaction
  of operations, committed on the last), `Done` (a `Slot`, or a
  `RequestCallback` on the executor's thread, a `fn` and a `usize` as
  every callback is), `ExecutorStats`. The loop takes replies and
  requests in one lock, hands back what finished, admits up to
  `in_flight` (400 by default), and sends once. Each operation runs as
  a query of its shape, from a pool the executor keeps per shape and
  lets go of once nobody holds the shape; rows are copied in and out,
  so nothing is allocated per request. Deadlines are checked at
  admission; a request that cannot be defined is rolled back before it
  is sent; a stopping executor fails what waits and finishes what is
  out; a request dropped undelivered, which only a panicking executor
  does, tells its slot (`IC_ERROR_INTERNAL_PANIC`). Tables and indexes
  are bound through the submitter, on the executor's connection.
- `Submitter::execute`, the blocking form, waits on the submitter's own
  slot: one submitter per thread.
- The C ABI: `IC_APID_EXECUTOR`, `IC_APID_SUBMITTER`, `IC_OP_SHAPE`,
  `IC_REQUEST`, and `ic_apid_submitter_execute` (chapter 04).
- `ic_bench --executors E --clients N`: N application threads, each one
  blocking call at a time through executor *i* mod E;
  `tools/perf_pass.sh` section 5. `ic_model executors=E clients=N`.

Measured (2026-10-15, the Mac, two release data nodes, `t9` by primary
key, 100 000 keys, 10 s; `target/perf-20261015-115301.log`):

| Run | Per second | Median call | 99th | Client CPU a call | Writes per 1000 | Requests a send |
|---|---|---|---|---|---|---|
| A: 64 threads, a connection each, one call at a time | 198 000 reads | 319 µs | 487 µs | 18.3 µs | 176 | 1 |
| B: 64 callers, one executor | 268 000 reads | 231 µs | 475 µs | 9.8 µs | 86 | 21.0 |
| B: 256 callers, two executors | 307 000 reads | 821 µs | 1 455 µs | 18.1 µs | 47 | 38.7 |
| B: 64 callers, one executor | 68 500 updates | 918 µs | 1 392 µs | 29.6 µs | 416 | 4.0 |
| Pipelined, one thread, batches of 200, for scale | 1.99 million reads | 158 µs a batch | 236 µs | 0.53 µs | 10 | 200 |

- **Form B against form A**, 64 threads either way: 36 % more reads, a
  median call 28 % shorter, half the client CPU. Twenty-one requests a
  send halve the writes per read.
- **Both are bound by latency.** Each caller has one call out, so the
  rate is the callers over a call's time: 64 over 231 µs is 277 000.
- **One executor is bound by its own thread.** It wakes every caller,
  and every caller goes to sleep and wakes: about 10 µs of CPU a call
  in all, against 0.5 µs pipelined, most of it the kernel's. At 268 000
  calls a second one thread has 3.7 µs for each, waking its caller
  among them; the model puts the limit there too (not measured on the
  executor's thread itself). The
  architecture page had predicted that batching would bring a call's
  cost near the pipelined figure; the wake-up is per call, not per
  batch, and it does not.
- **More executors scale as far as the cores do.** Two with 256 callers
  gave 15 % more, not twice: 256 runnable threads doubled each call's
  kernel time (8.3 to 16.2 µs) and preempted 3.45 million times in 10 s.
- **Updates** come back spread out, the commit taking each its own
  time, so a send carries four.

Against `ic_model`'s prediction, made before the measurement:

| Run | Model, as predicted | Model, caller's cost fitted | Measured |
|---|---|---|---|
| A, 64 threads | 238 000, 259 µs, 16.4 µs | — | 198 000, 319 µs, 18.3 µs |
| B, 64 callers, one executor | 193 000, 329 µs, 4.5 µs | 193 000, 328 µs, 9.2 µs | 268 000, 231 µs, 9.8 µs |
| B, 256 callers, two executors | 451 000, 562 µs, 4.3 µs | 391 000, 647 µs, 9.0 µs | 307 000, 821 µs, 18.1 µs |

The model put the limit where it is, on the executor's thread waking
its callers, and the batching where it is (63 writes per 1000 against
86). It counted half the CPU: what a caller spends going to sleep and
waking, which it had no part for. Fitted to the measurement as
`submit_ns`, 5 µs a call, now its default, the CPU matches. What it
still misses is the scheduler's cost of hundreds of runnable threads,
which a mean-field stretch does not see (chapter 12, "Executors").

What this leaves for later, kept in chapter 04: the wake-ups moved off
the executor's thread, to helpers or to a caller that spins briefly;
asynchronous C callbacks and Rust futures over executors, which a
service that wants the pipelined figures uses instead of blocking.

### 8.2 The protocol, seen and written down (1 week)

Chapter 05 §7 rewritten from captures of the reference's scans read with
the dissector (6.7) and from the author's answers; §16.4 holds what an
earlier reading of the source gathered, and what in §7 is wrong: `SCAN_REQ` (32), its flags and sections;
`SCAN_CONF` (29), per receiver; `SCAN_REF` (31), and when a close is
still owed; `SCAN_MORE_REQ` (28), per receiver and to close;
`SCAN_ROW_KEY_REP` (33) for takeover; batch sizes, timeouts, node
failure.

### 8.3 The scan core, on a connection (2 weeks)

- A scan runs on a coordinator record of its own. A locking scan
  started on a transaction, so that its rows may be taken over, takes
  it on the node and coordinator instance of the transaction's record
  and names that record; every other scan names none (the author,
  2026-10-16; chapter 04, chapter 05 §7.2). A scan naming none needs
  the author's mend of the coordinator's check on that word, RonDB
  d9f777a6847; on a tree without it such a
  scan may stop a data node.
  Records for scans are pooled per node and instance and taken ahead,
  so that nothing waits for one, an executor least of all.
- Receivers, one per fragment scanned in parallel, get ids in the
  object map that the routing of `ROW_DATA_REP` and `SCAN_ROW_KEY_REP`
  tells apart from queries; the transaction id and the generation are
  checked as for queries.
- Batch sizes from the API's configuration (`scan_batch_rows` 802,
  `scan_batch_bytes` 801, `scan_batch_bytes_total` 800) or the scan's
  own; at most 992
  rows a batch when locking, for takeover, and 4 000 for committed
  reads.
- The consumer sets the pace: a receiver is asked for more only when
  room for its next batch is reserved, each receiver on its own. Rows
  are copied out of the receive pages into the scan's batch buffers, so
  a parked scan holds no page. A batch is complete when its `SCAN_CONF`
  has come and as many words as it says. Every scan asks for the
  extended confirmation, five words per receiver (chapter 05 §7.2).
- Close at any time, as the reference does: wait for the batches asked
  for, then stop, then wait for the bare end of data. A `SCAN_REF` that
  owes a close gets one; the record is kept until the close is
  confirmed; rows that come late are dropped by generation. Since
  2026-10-21 the stop goes at once, the batches asked for not waited
  for, unless a transaction's pending takeovers hold it back (phase
  10, "Closing a scan at once").
- Errors: 296 when a parked scan passes `idle_transaction_limit` (130);
  274 and 266 for locks; 270 when a reading node fails (temporary: the
  scan starts again and rows come again); 4028 when the coordinator's
  node fails; a deadline of the client's closes the scan.
- Full table scans in every lock mode; a scan pruned to one partition
  by its distribution key (with 8.6's character-set hash) or by partition id.
  On a table with a partition hash fanout, a scan by distribution key
  covers every partition. Pruning it to the fanout's partitions is a
  later optimisation (the author, 2026-10-15; chapter 05 §7.2).

### 8.4 Three ways to consume a scan (1 week)

- **Asynchronous**, on a connection: batches complete in `poll`,
  through a callback per batch or a ready list, as queries do; the
  application reads a batch's rows and hands the batch back, which lets
  that receiver go on.
- **Synchronous**: `next_row` and `next_batch` with a wait, built on
  `poll`; a thread may have scans and queries in flight together.
- **Through an executor**: a scan goes to the executor with a reader,
  the application thread's end. A complete batch's buffer moves to the
  reader, and its receiver is asked for more only once the reader has
  handed that buffer back, whatever the lock (the author, 2026-10-16):
  a locking scan's rows stay locked while they are read, and memory
  stays within the receivers times the batch bytes. A flag of our own,
  `read_ahead`, off by default, lets a committed read's receiver go on
  at once instead, as the continuous scan of phase 10 would do at the
  data nodes. A slow reader parks only its own scan, never the
  executor's loop. The reader's
  synchronous `next_row` waits on a condition of its own; a Rust stream
  comes later over the same.
- Chapter 04, "Consuming scans", has the design, and the C ABI for
  scans on a connection and through an executor.
- **Built 2026-10-16**; the `scan_` integration group passes against a
  tree with the author's scan mends: the 7 tests of 8.3 and 5 new ones
  (`next_row` on a connection; a scan read row by row beside another;
  readers on an executor in every lock mode and with `read_ahead`;
  readers closed early, dropped and refused; a slow reader), and the C
  ABI's test. While one reader held a batch, five other readers on the
  same executor each read the whole table, in 7 ms together.
- Left for later: a Rust stream over the reader (kept for later with
  the Rust futures over executors: phase 11, §11.3); scans whose
  coordinator stays up but never answers still wait for the run's own
  `timeout_ms` or the coordinator's timers (from 8.3; ended with 4012
  in phase 11, §11.3).

### 8.5 Updating and deleting what a scan locked (3 days)

Takeover: rows with their keys (`SCAN_ROW_KEY_REP`), and a `KEY_OP_REQ`
on the owning transaction carrying the takeover words. A receiver is
asked for more only once every takeover of its batch has its
`KEY_OP_CONF`, since that request releases the batch's locks (chapter
05 §7.2).

- Built 2026-10-16 (chapter 04, "Taking scanned rows over"):
  `lock_scan_row`, `update_scan_row` and `delete_scan_row` on the row
  last read, as queries on the scan's transaction, in Rust and C. The
  second capture, read again, shows a key's operation number to be its
  row's place in its batch, and a locking scan's last batch to carry no
  rows, so every batch with rows to take over is followed by a request
  for more (chapter 05 §7.4). That request, and a close's stop, wait
  for the batch's takeovers.
- Integration tests in the `scan_` group: rows updated and deleted from
  exclusive and shared-lock scans, then committed and counted through
  MySQL; a lock taken over held to the commit against another
  transaction's no-wait read (635); takeovers on batches handed back at
  once and across a close; the refusals; and in C, every row updated.
- **Passes 2026-10-16**: the `scan_` group against
  a tree with the scan mends, the 12 tests of 8.3 and 8.4 and the 3 new
  ones, and the C ABI's test with its takeovers.

### 8.6 Character sets from the data nodes (1 week, with RonDB's new request)

Decided by the author, 2026-10-08, in place of the hand-written latin1
module planned earlier the same day:
- **What a character set is needed for:** hashing a distribution key
  with a character column, for exact placement, and merging the rows of
  an ordered index scan in order (8.7). Values pass as bytes; the
  coordinator hashes a key itself, so a key operation is right with any
  character set, and only our choice of node and our merge need the
  collation.
- **Where it comes from:** the data nodes. RonDB 26.04 main gets, in a
  separate task, a request that describes a character set and its
  collations as the table description request describes a table: the
  encoding, the weights and the ordering. iClaustron asks for one the
  first time a column names a character set it has not seen, as
  `table_bind` does for a table, and keeps it in the global dictionary
  (the shared dictionary cache) for every thread.
- **What may be compiled in:** character sets whose tables are public
  standards, with the source named in the code: the binary set (each
  byte is its own weight), the CP1252 code page as Unicode publishes it
  (MySQL's latin1 encoding, for text conversion), Unicode's own data.
  What MySQL alone defines, the weights and order of its collations,
  comes only from the data nodes.
- **The request, as RonDB 26.04 main has it (2026-10-08):**
  `COLLATION_DESC_REQ` (984) to the dictionary block, by collation
  number, collation name or character set name, answered by
  `COLLATION_DESC_CONF` (985) or `COLLATION_DESC_REF` (986), only by
  data nodes of 26.10.0 or later (chapter 05 §8.2). The answer gives the
  collation's names, its set's default and binary collations, flags (no
  pad, case sensitive, Unicode, ...), the bytes a character takes, how
  much a string grows as a sort key, the pad byte and the weight levels.
  Asked with weights, it also carries the weight string of every
  character and every contraction, at most 1 MB an answer, in as many
  round trips as the collation needs, each from the position the last
  gave; the data node serves one such request at a time and answers
  others busy. The codec, with the weight runs and contractions read and
  stepped, is in `ic_signals::collation_desc`; the dissector decodes the
  three signals and the weights of an answer that comes whole.
- **What the weights do not cover:** a few collations (czech,
  win1250ch, tis620) weigh a character by its neighbours, which
  per-character weights cannot rebuild, so their keys stay placed round
  robin. A no-pad collation's key is hashed with the collation's own
  function, which the author described (was Q16; chapter 05 §6.3).
- **Work:**
  - the request and its reply in `ic_signals`, and the round trips in
    `ic_apid::collation_client`, shown by `ic_desc --collation` and
    `--charset` (done 2026-10-09: the integration group `collation`
    passes against the development cluster; what was seen is in chapter
    05 §8.2). A sort key's length is not bounded by the sort-key growth
    word, which the 9.0.0 Unicode collations give as 0;
  - a character-set entry in the dictionary cache, fetched on first
    use and kept while the cluster connection lasts;
  - `hash.rs`: a character column in a distribution key, of a table or
    of a unique index, hashed with the fetched weights; until its
    character set is described, placement falls back to round robin, a
    hop, not a wrong answer;
  - the merge of 8.7 compares character columns by the fetched order;
  - `text_row.rs`, for the tools: text in and out through the
    compiled-in tables, hex where there is none.
- **Tests:** for each collation the data nodes describe, CHAR and
  VARCHAR keys covering every byte of a single-byte set, case variants
  and trailing spaces, inserted through MySQL into a table of many
  partitions: our hash's partition equals the one the data node reports
  (`key_op::read_partition`), and keys the collation calls equal land
  together; ordered scans over such columns return MySQL's `ORDER BY`
  order.
- **Exit:** placement and merge are exact for latin1 in all eight of
  its collations; another character set the data nodes describe works
  the same way and gets its own test when it is first used.

Placement done ahead of phase 8 (2026-10-12; the integration group
`charset` passes): `ic_apid::collation_map` turns a collation the data
nodes describe into the transform its keys are hashed through (pad
space: the padded sort key; no pad: FNV-1a over the weights;
utf8mb4_0900_bin: a fold of the bytes), decoding UTF-8, UTF-16, UCS-2,
UTF-32 and any set of one byte a character. Binding a table, or an
index, fetches the collation of each character column a key is hashed
by into the dictionary cache, once per collation for the process; a
collation that cannot place keys leaves them placed in turn.
`hash::partition_of` and `hash::index_partition_of` put character
columns through it, so tables and unique indexes with character keys
are placed exactly. Seen live to match the data nodes for latin1's
eight collations, utf8mb4's pad-space and fourteen of its 9.0.0
collations including Spanish, German, Swedish, Japanese and Chinese
tailorings, utf8mb3, ucs2, utf16, utf16le, utf32, latin2 and cp1251,
for keys of several columns and for unique indexes (chapter 05 §6.3).

Text in and out, built 2026-10-16 (chapter 04, "Records"):
`text_row` converts a character column's text through tables compiled
in from public standards: UTF-8 for utf8mb4 and, within the Basic
Multilingual Plane, utf8mb3; UTF-16 for utf16 and utf16le; UCS-2 and
UTF-32; and for latin1 the CP1252 code page as Unicode publishes it,
the five bytes it leaves unassigned taken as themselves. Binding
describes every character column's collation, not only a key's, once
a collation for the process and without its weights unless it places
a key, and keeps how its text is converted in the dictionary cache. A
column of another set is shown and given in hexadecimal, a CHAR padded
with the pad byte the description names. A CHAR is now shown without
its trailing spaces and a VARCHAR with them; before, both lost them.
The test `charset_text_in_and_out_through_the_tables` checks every byte
of latin1, and text in each Unicode set, against what MySQL converts
and stores, both ways, and latin2 and cp1251 in hexadecimal. It, the
`charset_` group and the whole integration run pass against
a tree with the scan mends (2026-10-16). The merge is 8.7's.

### 8.7 Ordered index range scans (1.5 weeks)

Bounds of every type, several ranges with their numbers; every fragment
scanned in parallel and the rows merged in order in the client, which
needs a row or the end from every fragment before it returns one;
descending order; character columns compared in their collation's
order (8.6), other types by type; a range pruned to one partition when it
fixes the distribution key.

- **Ranges as rows of a key record** (the author, 2026-10-17; chapter
  04, "Index scans"): `create_index_scan` with the index, a key record
  holding its columns and the record rows are read into;
  `add_scan_range` with a `ScanRange` and a low and a high row, encoded
  at once; `ScanArgs::ordered` and `descending`; `scan_range_no`.
- **On a connection, built 2026-10-17:** the bounds,
  section 2, in `index_scan.rs`, column by column as the reference
  sends them, a fixed prefix as equalities; the request naming the
  index, flag 15 in place of 13, and 14 for descending; range numbers
  read first in each row when a run has several ranges; pruning to the
  partition every range fixes; and the merge in `next_row`, which
  hands back the batches it has read, waits for a row or the end from
  every receiver, and takes the row whose range number, then order
  key, comes first (`index_order.rs`, `CollationMap::sort_key`).
  Binding an ordered index describes every character column's
  collation with its weights.
- **Tests**, in the `scan_` group, each against MySQL's rows, and for
  an ordered run against MySQL's `ORDER BY` order by dense rank:
  twelve ranges of an index over two columns, every bound type, open
  on either side, bounds at NULL and a range of no rows, each
  unordered, ordered and descending; three numbered ranges, each row's
  number checked, and the refusals of numbers; pruning, by a table's
  distribution key and by its primary key's ordered index, the run
  seen to have one receiver; ordered scans over sixteen types and over
  eleven latin1 columns in all eight collations, every byte and words
  that sort apart in some, and six utf8mb4 collations; rows taken over
  from an ordered exclusive scan and updated; and the refusals.
- **Passes 2026-10-17**: the eight new tests and the whole `scan_`
  group against a tree with the scan mends; the merge's order matches
  MySQL's for every type, collation and word tried.
- **8.7b, through an executor, built 2026-10-17**
  (chapter 04, "Index scans"): `ScanShape::new_index`,
  `ScanReader::add_range` and `range_no`. The ranges wait in the
  reader's feed for the executor to take as it starts the run, and
  their emptied set comes back for the next. The index scan's two parts
  are now apart in `index_scan.rs`: the `IndexShape`, which never
  changes and which a reader's shape holds too, and `RangeSet`s, held
  by whoever adds ranges. The executor's scan of an ordered run is
  unordered over every fragment, each batch moved with its receiver's
  place and last flag, and the reader merges, waiting for a row or the
  end from every receiver; with `read_ahead` a receiver's next batch
  waits behind its last. Tests in the `scan_` group: the twelve ranges
  of `ix_ab` through a reader, unordered, ordered both ways, reading
  ahead, and with shared and exclusive locks; numbered ranges; the
  refusals; a reader closed early and run again; and an ordered run of
  each latin1 collation, both ways. **Passes 2026-10-17**, with the
  whole `scan_` group, against a tree with the scan mends.

### 8.8 C ABI and examples (3 days)

Scans in `ic_capi`, documented as in phase 7; examples in Rust and C: a
full scan, a range scan, a scan that updates, a scan through an
executor.

- **8.8a, the C ABI for index scans, built 2026-10-17** (chapter 04,
  "Index scans"): `IC_SCAN_RANGE` and
  `ic_scan_range_init`; `ic_apid_index_scan_create`,
  `ic_apid_conn_add_scan_range` and `ic_apid_scan_range_no` on a
  connection; `ic_scan_shape_create_index`, `ic_scan_reader_add_range`
  and `ic_scan_reader_range_no` through an executor; `ordered` and
  `descending` at the end of `IC_SCAN_ARGS`; `IC_ERROR_BAD_RANGE`. The
  header regenerated by cbindgen. The C ABI's test reads a range in
  order both ways, two numbered ranges, and the same through an
  executor, and checks the refusals; it and the other C ABI tests pass
  (2026-10-17).
- **8.8b, the examples, built 2026-10-17**: `scan`,
  `range_scan`, `scan_update` and `scan_executor`, in Rust and in C
  (`examples/README.md`). They write rows of their own, ids 200 to 299
  with val the id negated, which no other example writes, and
  `setup.sql` gains the ordered index `t1_val`. The update changes the
  name, not the column the scan goes by. The C one with threads uses
  POSIX threads, `-pthread` in the Makefile.
- **8.8c, the exit's runs, pass 2026-10-17** against
  a tree with the scan mends, and with them phase 8's exit is met: the
  `exit` group's `exit_a_scan_of_a_million_rows_counts_what_mysql_counts`
  fills a table through an executor, sixteen threads of transactions of
  250 writes, and counts and sums it by a scan of every fragment, on a
  connection and through a reader, against MySQL's `COUNT(*)` and
  `SUM`; `exit_one_executor_serves_1000_threads_scanning` gives a
  thousand threads a reader each, half reading a whole table, some
  reading ahead, half an ordered range of `ix_ab`; and the `failure`
  group's `failure_a_data_node_restarted_during_a_scan_fails_it_and_a_retry_reads_all`
  restarts a data node at once (`RESTART -a`) under a shared-lock
  scan, which reads half its fragments there whichever node
  coordinates, wants a temporary error, not the run's deadline, and
  then every row once from the scan run again. Range scans with every
  bound type, `ORDER BY` order in every latin1 collation, and takeovers
  have their tests already (8.5, 8.7). NDB's 270, a node shutting down,
  is now in the error table, temporary as NDB classes it; until then a
  scan failing with it was taken as a permanent error.

Exit: a scan of a million rows, parallel over every fragment, counts
what MySQL counts; range scans with every bound type return what MySQL
returns, and in MySQL's `ORDER BY` order for latin1 columns in each
collation; updates and deletes by takeover; a scan through an executor
serving 1 000 application threads; a data node killed during a scan
gives a temporary error, and the scan started again completes.

## Phase 9 — 0.3: basic interpreter, AUTO_INCREMENT (4–5 weeks)

### 9.1 A basic interpreter (3 weeks)

- The encoding learned from captures of the reference's interpreted
  operations, read with the dissector, and from the author, and written
  into chapter 05 §9 in our words, with names of our own for the
  instructions. The author's account came on 2026-10-19 and is in
  §9.1–9.5, checked against the six programs of `scans2.pcap` (§9.6);
  questions one at a time in §9.8. The dissector decodes programs, a
  scan's and an interpreted `KEY_OP_REQ`'s, instruction by instruction
  with our names (2026-10-19), and `tools/interp_capture.sh` captures
  MySQL's: conditions of the kinds `scans2.pcap` lacks, key operations
  with conditions true and false, and the AUTO_INCREMENT counter's
  updates with their final reads. Read the same day (chapter 05 §9.6):
  MySQL's scans showed IS NULL, a column pair, CHAR, unsigned 64 bits,
  NOT, OR and LIKE, and its NULL logic; the counter's programs came as
  §16.5 reads them; but MySQL sends no program with a key operation,
  so our refused key operations are seen first in our own tests.
- Basic first (author, 2026-10-08): conditions comparing a column with
  a constant or with another column (=, <>, <, <=, >, >=; latin1
  strings by their collation), IS NULL and IS NOT NULL, AND, OR, NOT;
  on key reads, updates and deletes, and as scan filters. Assignments:
  a column set to a constant, or to itself plus or minus a constant. A
  conditional update or delete. A column's value read after an update,
  which AUTO_INCREMENT uses.
- A missed filter refuses with 6000, ours, where it is to abort, and
  with 626 where it is not (author, 2026-10-19; chapter 05 §9.4): a
  scan's filter skips the row with 626; a key operation keeps today's
  abort option and defaults, and refuses with 6000 when it aborts on
  error, with 626 when it ignores errors.
- Registers allocated over the eight there are, and
  `IC_ERROR_CONDITION_TOO_COMPLEX` beyond them, as decided.
- Later: LIKE, regular expressions, the memory regions for
  spilling, and the rest of the builder in `ic_apid.h`.
- **9.1a, the encoding, built 2026-10-20** (`ic_signals::interp`):
  the basic instructions as `IC_INSN_*`; a `ProgramWriter` that hands
  out labels and puts the jumps' distances in when the program is
  finished, keeping what cannot be encoded (a ninth register, a column
  id or value beyond the field) as its error until then; the column
  tests with their comparison and NULL rule; the refusal codes 626 and
  6000; the five-part column section, which a scan's section is now
  built by too; the interpreted flag, bit 15 of a key operation. Its
  tests are MySQL's programs from both captures, word for word: the
  scans' conditions of every kind seen and the counter's two programs.
  The error table knows 6000, and the data node's refusals of a
  program the basic interpreter could meet (871, 872, 876, 878, 879,
  882, 888).
- **9.1b, the builder**: conditions and assignments built bottom-up
  as a tree and compiled whole at `finish`, constants taken from rows
  as ranges are, and a program used again with only its inputs set
  for each operation, kept beside the records, on a shape, a query or
  a scan, with its inputs beside the rows, and an update's reads
  after it by a record of their own, into a row of their own (author,
  2026-10-20; chapter 04, "Conditions and assignments"; chapter 05
  §9.5). The builder and its compiler built 2026-10-20
  (`ic_apid::program`): NOTs taken down to the terms, ANDs and ORs
  flattened into one level of jumps each, column tests where a column
  meets a constant or a column of its type, registers for inputs,
  integers and sums, the refusal's code set as the program goes out,
  and the inputs it reads. Its tests are MySQL's programs where ours
  come out the same, its NOT one jump shorter, and 600 trees of every
  kind run on a model of the interpreter against SQL's logic over 144
  rows each. `READ_INPUT` and the inputs' encoding are in
  `ic_signals::interp`; the error table knows 846 and 937–939, and
  ours 7164 (`IC_ERROR_NOT_COMPARABLE`) and 7165
  (`IC_ERROR_BAD_PROGRAM`). Then, the same day, programs on a
  connection's queries and scans and on an executor's shapes, as
  chapter 04 has them: an operation with a program goes interpreted,
  its column section in five parts, the inputs in front of the reads,
  its refusal's code by its abort option; an update's reads after come
  into a row of their own; a reader's inputs go to the executor in the
  feed, as its ranges do. Tested by the sections an interpreted update
  and a filtered read send. C the same day (chapter 04, "Functions",
  Programs): a builder handle with values and conditions as ids in it,
  a program handle, and a setter for each place a program goes; the
  header's new part written from the Rust by a script that gives
  cbindgen's own output for the scans through an executor word for
  word. Then the exit's groups, written the same day:
  - `where`: 400 rows filled by MySQL, with latin1 strings whose case
    the collation folds, one with a trailing space, a CHAR, an
    unsigned column and BIGINTs beyond 32 bits, NULLs in every
    nullable column. A hundred conditions are drawn, every kind of
    term the compiler knows joined by AND, OR and NOT, with inputs
    and sums. Each filters a scan on a connection, a scan through an
    executor, a range of an ordered index, and key reads of every row
    on a connection and through an executor, and each must give the
    ids MySQL's SELECT gives.
  - `assign`: twin tables with the same 200 rows. Sixty statements are
    drawn, conditional updates of constants, sums and inputs, some
    assigned only under a condition of their own (MySQL's `IF`), and
    a few deletes; ours runs on one twin, alternately on a connection
    and through an executor, MySQL's on the other, and the twins must
    match after each. The counter reads its new value back after each
    of forty updates, on a connection and through an executor; a
    missed condition rolls back with 6000 where the operation aborts
    on error, and fails alone with 626 where it ignores errors, for
    writes and for a locked read.
  - The C ABI's: a filtered scan, a guarded update that says 6000 or
    passes, and the counter through an executor with its reads after
    (`crates/ic_capi/tests/c_api.rs`).
- Exit: integration groups `where` and `assign` match MySQL on
  generated data, on key operations and on scans. **Met 2026-10-20**:
  both groups and the C ABI's test passed against the dev cluster on
  their first run, every drawn condition and statement agreeing with
  MySQL.

### 9.2 AUTO_INCREMENT and tables without a primary key (1.5 weeks)

From reading (chapter 05 §16.5):
- The counter is one row per table in the counter table, looked up by
  its stored name (`sys/def/SYSTAB_0`), keyed by the table id and
  holding the next value not handed out. The client that creates a
  table writes its row; MySQL servers do.
- Values are taken by one interpreted update that adds n × step and
  reads the new value back, in a transaction of its own placed by the
  counter row's key: one round trip, the lock held only inside the data
  node. They are handed out from a range the client keeps per table;
  the prefetch is ours to choose (Q13, decided 2026-10-20: 4096), step
  and offset follow MySQL's `auto_increment_increment` and
  `auto_increment_offset`, one pair for the process in
  `GlobalOptions`, 1 and 1 by default (author, 2026-10-20). Values are
  unique across API nodes, not ordered, and unused ones are gaps.
- An explicit value above the counter moves the counter past it, only
  ever upwards, by an interpreted update that writes only if larger; a
  value inside our own cached range moves only the cache. The counter
  can be read without reserving.
- A table without a primary key has a hidden key column, last, stored
  as `$PK`, BIGUNSIGNED, taking values from the same counter. Inserts
  need only that. Reads, updates and deletes need the key, which only a
  scan returns (phase 8).
- Temporary errors are retried inside the call, the first pause 100 µs
  and doubled after each failure, failing once 3.6 s have passed
  (author, 2026-10-20).
- Values are asked for by a call of their own, and the application puts
  them in its row; an explicit value is reported by another call, which
  moves the counter (author, 2026-10-20; chapter 04, "AUTO_INCREMENT").
  One range per table for the whole process, under a mutex, refilled
  by the thread that finds it used up; 4096 values reserved at a time
  by default, a size per table beside it, and blocks of consecutive
  values for inserts of many rows (author, 2026-10-20, Q13). The same
  calls on an executor's submitter, and a peek at the counter without
  reserving (author, 2026-10-20). Refills go on a connection the
  process keeps for the counters, from a connection and a submitter
  alike (9.2a). A table without a
  primary key shows `$PK` as the ordinary column it is, its value
  taken with the same call, `table.hidden_key()` naming it (author,
  2026-10-20). Values are returned unchecked against a column
  narrower than 64 bits, which is the schema's error (author,
  2026-10-20).
- Built in three steps: **9.2a** the counter on a connection (the
  range on the shared description, refills, blocks, explicit values,
  the peek, the retries and the options), its programs checked against
  MySQL's counter update as captured (§9.1); **9.2b** the same through
  an executor's submitter, and in C; **9.2c** the hidden key
  (`hidden_key`, the field flags) and the exit's group against a MySQL
  server.
- **9.2a, written 2026-10-20** (`crates/ic_apid/src/auto_increment.rs`):
  the range on `TableDef` under a mutex of its own, taken before every
  other (mutex levels renumbered, chapter 02); the counter's own
  connection in the global's shared part, let go of when the global
  goes; `auto_increment`, `_block`, `_seen` and `_peek` on a connection;
  `set_auto_increment_prefetch`, `auto_increment_column` and, a step
  early, `hidden_key` on a table; the prefetch, step and offset in
  `GlobalOptions`; `IC_ERROR_NO_AUTO_INCREMENT` (7166). The counter's
  two programs, an add of input 0 and a move up only, are the
  interpreter's from 9.1; unit tests check the range's arithmetic
  against the reference's, the add's words against MySQL's capture,
  and both programs on the model interpreter; the `auto_increment`
  integration group takes values, blocks and explicit values beside a
  MySQL server's inserts into one table, and reads the counter after
  each.
- **9.2b, written 2026-10-20**: the same four calls on a `Submitter`,
  the connection's code on the global's shared part, which the
  executor's shared state now holds; a stopped executor's submitter
  refuses them. In C, the eight calls,
  `ic_table_def_set_auto_increment_prefetch`, the three options at the
  end of `IC_GLOBAL_OPTIONS`, read and written field by field so that
  0.1's shorter struct keeps working, the two flags of `IC_FIELD_INFO`
  in what was its padding, and `IC_ERROR_NO_AUTO_INCREMENT`; the
  header's new part written from the Rust as cbindgen writes it. Tests:
  the `auto_increment` group's second test takes a table's first value
  in a callback on the executor's own thread, so that its refill goes
  from there, then from a connection and a submitter in turn, the
  table bound through each, inserts them through the executor beside
  MySQL's, and moves the counter through the submitter; the `c_api`
  group's sets the prefetch in the global's options and on the table
  handle and checks each refill's size by the counter, takes values,
  blocks and explicit values on a connection and through an executor,
  reads the field flags, and sees a stopped executor's submitter
  refuse; unit tests check 0.1's shorter options and the field info's
  size.
- **9.2c, written 2026-10-20**: nothing new in the library for the
  hidden key, which records, key operations, scans and takeovers
  already handle as any column. `ic_trans` takes `--auto-increment`,
  its run of keys one block from the table's counter, the key that
  column alone (a hidden key is), and `--keep`, the rows left in
  place. The exit's tests, in the `auto_increment` group:
  - `auto_increment_inserts_beside_mysqls_give_no_duplicate`: ten
    rounds of a hundred rows of MySQL's, then twenty of ours, each
    value asked for alone, the table's prefetch 7 so that the two sides
    take from the counter in turn; then five hundred of MySQL's from a
    thread of their own while five hundred of ours go in; every row
    inserted, and MySQL's values past our first. Then MySQL's explicit
    value past the counter, after which our next refill starts past
    it, and ours, after which MySQL's next six hundred rows are all
    past it: its own explicit value had emptied its range (chapter 05
    §16.5).
  - `auto_increment_keeps_the_step_and_offset_but_not_for_a_hidden_key`:
    a global with step 10 and offset 3 hands out 10 k + 3 and reserves
    4096 steps a refill, and a hidden key's values still one apart.
  - `auto_increment_a_table_without_a_primary_key_works_by_its_hidden_key`:
    `$PK` as the dictionary has it; forty inserts of ours beside
    MySQL's; a read, an update and a delete by the hidden key; a
    locking scan that takes our rows over, updating the even and
    deleting the odd; and MySQL updating and deleting our rows by its
    own scans.
  The `c_api` group's test reads a hidden key's flags too. By hand,
  `tools/ai_interleave.sh`: MySQL clients inserting batches into one
  table, on one or both MySQL servers, for as long as runs of
  `ic_trans --auto-increment --keep` go in, two processes at once;
  then every run and batch must have succeeded, every row be there,
  the rows switch between the two sides in id order, and after
  MySQL's explicit value past the counter, `ic_trans`'s next keys
  start past it.
- Exit: inserts from `ic_trans` and from a MySQL server, interleaved
  into one AUTO_INCREMENT table, give no duplicate; an explicit value
  moves the counter for both; on a table without a primary key, inserts,
  then a scan with updates and deletes by takeover. **Met 2026-10-20**:
  the `auto_increment` group and the `c_api` group's test passed against
  the dev cluster, the hidden key's test after a fix to the test itself
  (it compared a text column's value without the quotes the text form
  gives it); and `tools/ai_interleave.sh` with its defaults, twenty
  `ic_trans` runs of 500 rows, two at once, beside two MySQL writers:
  416 400 rows, every id once, 10 000 of them `ic_trans`'s, the rows
  switching between the two sides 34 times in id order, and after
  MySQL's explicit value 1 488 320, `ic_trans`'s keys starting at
  1 488 321. With 9.1, phase 9 is done.
- Examples, written 2026-10-20 in Rust and C: `conditional_update`, an
  optimistic update committed and then refused with 6000, a counter
  read back after its update, and a filtered scan; `auto_increment`,
  values one at a time and as a block, an id of the application's own,
  and a table without a primary key inserted into, scanned and deleted
  from by its hidden key (`setup.sql` makes `ic_ex.t2` and `ic_ex.t3`
  for it).

## Phase 10 — Scans completed (2 weeks)

The three scan items left from phase 8 (the author, 2026-10-20). How
each is designed, and the exit, are agreed with the author before it is
built, as in the phases before: all three were, on 2026-10-21. They
are built in this order: closing at once first, whose dropping of rows
that come late the continuous scan's close then uses; the continuous
scan; the fanout pruning, which combines with it.

- **Four receivers per fragment for committed reads**, the continuous
  scan (`SCAN_REQ` flag bit 2, chapter 05 §7.2): a committed-read scan
  goes on in the data node after it has reported rows to the API, which
  raises the scan rate and suits an executor's readers, whose
  `read_ahead` of 8.4 is our stand-in for it. Committed reads only
  (2202 otherwise; never a scan that locks, so no takeovers), the
  receivers a multiple of four (2201), four in a row for each fragment.
  A fragment's batches come in its four receivers in turn. The
  fragment runs one batch ahead: once it has reported a batch it fills
  the next receiver, and waits there until the batch reported is named
  back in `SCAN_MORE_REQ`. What is named back is the fragment record,
  the same pointer for the four receivers, once for each batch. Naming
  back batch k lets batch k + 2 come, so ours names k back once the
  fragment's batch k − 2 has been handed back, whether or not k's rows
  have been used, the data nodes holding nothing for rows delivered.
  The four receivers' roles: one being read, one waiting behind it,
  one being filled, one cleared for the next (the author, 2026-10-21).
  The receiver with a fragment's last batch alone says done, its three
  companions done with it and named back no more (the author,
  2026-10-20; chapter 05 §7.2, flag bit 2). A scan asks for it
  with `ScanArgs::continuous`, off by default, and `IC_SCAN_ARGS`
  gains the field at its end; a connection's scans and an executor's,
  table and index scans, ordered runs included (the author,
  2026-10-21; chapter 04, "Scans"). A batch's default bytes divide
  parameter 800 over all four times as many receivers, as the
  reference does, so the bytes in flight stay within 800 (the author,
  2026-10-21). `read_ahead` with it is refused, the continuous scan
  being what it stands in for (the author, 2026-10-21). Closed with
  fragments a batch ahead, a scan drops the rows of those batches that
  come after the end of data, by the run's transaction id and receiver
  ids, and waits for nothing more (the author, 2026-10-21).
- **A fanout table's scans pruned to its partitions**: on a table with
  a partition hash fanout a scan by distribution key covers every
  partition today, which is correct (8.3). Phase 10 adds the fanout
  hash (chapter 05 §6.3, step 3), refused so far: the hash worked out
  in two steps, the base columns and the detail columns apart, with
  key operations otherwise unchanged (the author, 2026-10-21). An
  index scan whose ranges fix the base columns by equality, the same
  in both bounds, hashes them and names the base hash (word 5's bit 31
  and word 11, chapter 05 §7.2), and the coordinator scans only the
  fanout's fragments: in a 1:1:4 table an equality on the primary
  key's first column leaves 4, and the API sets up 4 receivers, or 16
  in a continuous scan, which combines with it (the author,
  2026-10-21). A run whose ranges fix the whole distribution key goes
  to its one partition by the full hash, as on any table. We never
  send the request that 2204 refuses (2203 before the kernel's mend
  of 2026-10-15, chapter 05 §7.2).
- **Closing a scan at once**, with batches on their way: stop sent
  without first waiting for every batch asked for, as the coordinator
  allows; phase 8 waits, as the reference does (chapter 05 §7.2,
  §7.3 question 9). Rows of a batch still on its way that come after
  the end of data are dropped by the run's transaction id and receiver
  ids, as for a continuous scan's batch ahead (the author, 2026-10-21).
  At once for a committed read, a locking scan with no transaction, and
  one whose transaction is rolling back; a locking scan on a
  transaction still going, started or asked to commit, first waits
  until its pending takeovers have been received (the author,
  2026-10-21; chapter 04, "Scans"). Every close takes this path.

Exit for the continuous scan (agreed with the author, 2026-10-21):

- The same rows with `continuous` on as without: a connection's
  committed reads (`scan_reads_every_row_in_each_lock_mode`), an
  executor's table and index scans (`scan_through_an_executor`,
  `scan_index_through_an_executor`), and ordered runs in MySQL's order
  in each latin1 collation, on a connection and through an executor.
- Many turns round the four receivers:
  `scan_with_small_batches_and_few_receivers` with it on, each
  fragment's fifth, ninth and later batches in its first receiver
  again.
- A scan closed with fragments a batch ahead, and run again at once,
  reads every row once, none of them from the run closed.
- A slow reader through an executor holds at most three batches of
  each fragment, and the other scans go on (three, not two: corrected
  as built, 2026-10-21).
- `continuous` with a locking scan, and with `read_ahead`, refused with
  `IC_ERROR_NOT_SUPPORTED`.
- The million-row scan counts what MySQL counts with it on, and is
  timed with it on and off. Where few rows are filtered out it should
  be significantly faster, probably by more than 10%; with long
  batches and most rows filtered out the gain is smaller (the author,
  2026-10-21). So it is timed both ways: every row returned, where a
  gain short of 10% is looked into before the item is closed, and with
  a filter that passes few rows, its times recorded.
- A C test that sets `IC_SCAN_ARGS.continuous`; a capture read with
  the dissector, showing flag bit 2, four receivers per fragment and
  `SCAN_MORE_REQ` naming fragment records; unit tests for the k − 2
  rule, the batch sizes and the merge round the four receivers.

Met 2026-10-21: built, and every test above passes, with phase 8's
scan tests unchanged. The capture (chapter 05 §7.4,
`~/captures/continuous.pcap`) shows each fragment record's batches
strictly in turn round its four receivers, one name back for each
batch but the last. The million rows, best of three, the rows counted
alone (`continuous_a_scan_of_a_million_rows_on_and_off`):

| Build | Case | Off | On | Faster |
|---|---|---|---|---|
| release | every row, every fragment at once | 65 ms | 44 ms | 33% |
| release | every row, one fragment at a time | 281 ms | 157 ms | 45% |
| release | every row, through an executor | 75 ms | 45 ms | 40% |
| release | one row in a hundred | 22 ms | 22 ms | 0% |
| debug | every row, every fragment at once | 403 ms | 401 ms | 1% |
| debug | every row, one fragment at a time | 647 ms | 428 ms | 34% |

What was looked into: the first timing turned each row's column into
text and parsed it, and in a debug build that per-row work made the
client the bottleneck, so a batch was always waiting and there was
nothing for the continuous scan to save (2%). Counted alone, and in a
release build, every case that returns every row is a third or more
faster; with a filter that passes few rows the scan's time is spent in
the data nodes, and the two are the same, as the author expected.

Exit for the fanout pruning (agreed with the author, 2026-10-21), an
integration group `fanout` on tables made as the tree's own test makes
them, 1:1:4, 2:1:4, and 1:2:4 with `PARTITIONS 8`:

- The hash against the data nodes: for every row, the partition our
  two-step hash gives is the one the `IC_COL_PARTITION` pseudo column
  reads back, as the plain hash was checked, with integer and
  character key columns.
- Key operations placed: reads, inserts, updates and deletes by key go
  to a node holding the row's partition, and what they do matches
  MySQL.
- The base columns fixed by an equality: an index scan returns what
  MySQL selects, with the fanout's number of receivers, or four times
  as many with `continuous` on; an ordered run in MySQL's order; a
  capture showing bits 26 and 31 and word 11. The base columns are
  taken by column, wherever they are in the index, not only from an
  index that begins with them as the reference requires, and a test
  covers an index where they are not first.
- The whole key fixed: the run pruned to its one partition, bits 26
  and 30.
- A range that leaves a base column open: unpruned, every fragment.
- Timed: a scan that filters away most of a table's partitions, on a
  table with many of them and a fair number of rows, should be a lot
  faster than unpruned, since it avoids a great many tree searches
  that find nothing (the author, 2026-10-21). The same rows in a table
  without the fanout, where the same equality prunes nothing, are
  scanned beside it, and both times recorded.

Met 2026-10-21: built, and every test above passes, the `scan_index`
group unchanged. The capture (chapter 05 §7.4,
`~/captures/fanout.pcap`) shows bit 31 and the base's first hash
value in word 11 for every run whose ranges fix a base, the same value
for one base through two indexes, bit 30 for the whole key, and every
fragment when a base column is open. Timed in a release build
(`fanout_a_scan_by_its_base_skips_the_other_partitions`), 100 000 rows
in 32 partitions, scans of one value of the base, 100 rows each:

| | Fanout table, 4 partitions | Plain table, 32 partitions | |
|---|---|---|---|
| 300 scans one at a time | 17 ms | 23 ms | 26% less time |
| 1 600 scans, 16 at a time | 28 ms, 57 142 a second | 99 ms, 16 161 a second | 72% less time |

One at a time a scan's time is mostly its round trips, and a plain
scan's fragments are read side by side, so the gain is modest; many at
once the data nodes' threads limit, and the fanout table's scans do an
eighth of the work. The first timing, which ran the fanout table first
and once, showed no gain: its runs also filled the record pools.

Phase 10 is complete (2026-10-21): the continuous scan, the fanout
pruning, and closing a scan at once, each with its exit met. Phase 11
follows.

Exit for closing a scan at once (agreed with the author, 2026-10-21):

- A committed read closed with every receiver's batch on its way, on a
  connection and through an executor, and run again at once: the
  second run reads every row once. A capture shows the stop sent before
  the first `SCAN_CONF`, and rows after the end of data dropped.
- A locking scan with no transaction, closed with batches on their
  way: its rows unlocked at once, a key operation from another
  connection getting the lock without waiting.
- A locking scan on a transaction, closed with takeovers pending: the
  stop sent only after their replies, in that order in the capture;
  the taken-over rows' updates commit, and the rows not taken over are
  unlocked.
- The same scan with its transaction rolled back, then closed: the
  stop waits for no takeover, and no row stays locked after the
  rollback.
- A timeout's close and a stopping executor's, at once.
- Phase 8's close tests unchanged: `scan_closed_early_and_run_again`,
  `scan_takeovers_a_batch_at_a_time_and_across_a_close` and
  `scan_through_an_executor_closed_early_dropped_and_refused`.
- Unit tests for when each close sends its stop, by lock and by
  transaction state.

Met 2026-10-21: built, and every test above passes, phase 8's close
tests unchanged with them. The capture (chapter 05 §7.4,
`~/captures/close.pcap`) shows the stop right behind the request and
the bare end of data with no batch reported between, and the stop of a
close on a transaction that goes on only after its takeover's reply.
Rows of the batches on their way all came before the end of data in it,
so none were counted late there; signals that come after a run has
ended are counted by `late_scan_signals`, apart from `unexpected`.

## Phase 11 — Hardening, and what early applications need (open)

After phase 10 the work stops (the author, 2026-10-20): to harden the
code, and to find out, with early applications, whether anything more
is needed for a first version. What it holds is gathered as it is
found; the list known at its start is worked through in §11.3.

### 11.1 The author's first review (2026-10-21)

Five comments, each checked against the code and fixed (all five held):

1. A synchronous key operation sent its request, which names a
   coordinator record, over whatever link was current, not the
   record's: now sent, and its replies waited for, on the record's own
   link (`send_on`, `expect_several_on`), and so are the requests that
   allocate records, which had the same window.
2. A bind from a callback run inside a dictionary fetch could wait for
   ever: for the fetch it interrupted, or, across two threads, for one
   waiting in turn for it. A thread inside a fetch of its own now never
   waits for another's: the bind is refused with
   `IC_ERROR_NOT_SUPPORTED`, which the author chose over fetching the
   description again inside (2026-10-21).
3. A synchronous unique read refused before anything was sent, as a
   NULL key is, left its transaction and coordinator record open for
   good, and one that timed out left its query and transaction behind.
   Every such helper now rolls back what it opened, waits for it to end
   (up to the reply timeout and a second, where it gave up after 10 s;
   as long a wait is as the reference's, whose NDB API gives up after 6
   minutes: the author, 2026-10-21) and closes it; the key operation
   helpers free a record whose transaction may still be open.
4. A committed read whose confirmation named a reading node already
   lost was not looked at again until the next link change, and waited
   for the reply timeout: it now fails with 4119 at that poll.
5. A table or index found changed or gone (241, 284) in a
   transaction's abort report, which is how the coordinator usually
   reports them for key operations, was not let go of: it is now, for
   each query still waiting, before their callbacks run. On every path,
   a refusal, a scan's and the report, every code NDB classes as a
   schema error now lets go, 283, a drop in progress, among them, as
   MySQL's handler does (the author, 2026-10-21).

Found after it, by the full suite: a request sent to be waited for
failed with another node's lost link, though it had gone, when
something was still packed for that node; it now fails only on its own
link (chapter 02). And `flush` always polls: a send that failed with a
lost link is no error of it (the author, 2026-10-21; chapter 04).

### 11.2 The author's second review (2026-10-21)

Eight comments, each checked against the code and fixed; all eight
held, two of them in part:

1. A send-pool job left from a replaced link could write the new link's
   socket beside its writer, or clear its claim: a job now names its
   link's generation, and one of a link gone does nothing.
2. A C read given one buffer for its key and its row made overlapping
   shared and mutable references: the key is copied aside first when
   they overlap (an inline buffer, a vector past it), and the docs say
   the two may be one buffer.
3. Five C structs with a size, `IC_READ_KEY_ARGS`, `IC_WRITE_KEY_ARGS`,
   `IC_SCAN_ARGS`, `IC_SCAN_RANGE` and `IC_TAKEOVER_ARGS`, were copied
   whole before their size was checked, reading past a shorter one: the
   size is now read alone first, a short struct refused unread, and an
   init given too short a size writes that size alone. The header's
   promise that an older program gets the fields it knows is narrowed
   to the structs read field by field, the option structs and those
   the library fills; a shorter argument struct stays refused (the
   author, 2026-10-21).
4. A read-ahead scan through an executor let every receiver go on as
   its batch moved, so a paused reader buffered the whole result: a
   receiver now has at most two batches out, as chapter 04 says.
5. A scan whose filter used a disk column the record does not read told
   the data node not to read the disk (927): a program's disk use is now
   noted when it is finished, and lets the scan read the disk. Key
   operations never ask that, so they were not affected.
6. An executor's reader went on giving the rows it held after its run
   failed: it now lets them go at once. A connection's scan already did.
7. A synchronous key operation ended by a schema error kept its table
   cached: it now lets it go, as the transaction path does.
8. A coordinator record whose allocate was given up on after five
   seconds was never freed when its answer came late: the late answer
   now frees it, over the link it was asked on.

### 11.3 From the list (2026-10-21)

- A connection freed while its scans' pool waited for an allocate,
  which the pool asks ahead as each scan starts, left that record held
  at the coordinator until the link went, and a later connection given
  the block number could take its answer as its own. The free now
  waits for its allocates' answers, 5 s at most, taking nothing else
  in and running no callback, and gives each record back; a block
  number with an answer still out, or with an allocate given up on,
  rests in the thread table until that link has gone (the author's
  choice; chapter 02, "Data flow for a scan"). The integration test
  `scan_a_connection_freed_while_a_record_is_asked_for_gives_it_back`
  counts, through `ndbinfo`, the records the freed connection's block
  still holds.
- A bind inside a callback was listed as failing for a table whose
  description comes in fragments, the callback's wait holding them
  back. Read again, it does not: every fragment carries the whole data
  of its signal, the request's number first (chapter 05 §2.1), so the
  wait (`poll_for_reply`) claims each fragment of its reply and joins
  them; only other trains' fragments wait for the outer poll. Its
  comment read otherwise and now says what the code does. The
  integration test
  `dict_a_description_in_fragments_is_bound_inside_a_callback` binds,
  in a query's callback, a table of 401 columns whose description is
  well over a data node's 7 400 words, and passes (2026-10-22).
- A scan whose coordinator stayed up but sent nothing back waited for
  its own `timeout_ms`, if it had one, or for ever: for the record its
  pool had asked for, which nothing gave up on, for a batch, or for its
  stop's answer, which even a run closed for its deadline waits for. A
  poll now ends, once a second with the transactions' check, every run
  that waits for its coordinator and has heard nothing from it for six
  minutes, a fixed wait whatever a transaction waits for its replies
  (the author, 2026-10-22; chapter 05 §7.2, and §7.3 question 15):
  with 4012, unless it had failed already or was closed for its
  deadline. Its record is lost and freed with `COORD_FREE_REQ`, for
  which the coordinator closes the scan; a run that waited for a
  record gives up its pool's requests, and a record that comes later
  is freed as it comes. Rows and answers that come later for a record
  given up on count as late (`late_scan_signals`). The heartbeat to
  the API for a long scan is RonDB's to add (chapter 05 §7.3). Tests:
  unit tests of when a run waits for its coordinator and of when six
  minutes have passed, which pass, as does the `scan` group beside the
  new check (2026-10-22). No cluster test reaches the 4012: a data node
  that stops loses its link to missed heartbeats within seconds, long
  before six minutes, and the scan fails that way; only a bug in a
  coordinator that stays up leaves it waiting that long.
- A Rust stream over the scan reader (8.4) is weighed and kept for
  later, with the Rust futures over executors (the author, 2026-10-22;
  chapter 04, "Kept for later"). Threads read a scan's rows with the
  reader's `next_row` loop already; a stream alone would give async
  code scans but no futures for key operations, and the ecosystem's
  `Stream` trait is a crate beyond std and libc. No code changes.
- Chapter 10's open questions Q2, Q5, Q11 and Q12 were settled in
  fact, and are recorded there as decided (2026-10-22): the
  TLS-capable socket auth line only, with no fallback to the legacy
  one; 26.10.0 announced in both version words, which every 26.10
  cluster since phase 3 has accepted, as it has the line; the names of
  §6.1 as they stand; and the refusals of §6.5, item 8. Q6, the
  languages for smoke bindings, stays open with the bindings, which
  are later. No code changes.
- A transaction waited for its replies, before 4012, for the larger of
  two minutes and the data nodes' check period plus lock wait limit
  (parameters 129 and 131), as the reference's asynchronous path does;
  its synchronous execute waits three times that. 4012 is not a lock
  or deadlock timeout, which the data node reports itself: it says the
  data node will never answer, and after six minutes it never will
  (the author, 2026-10-22; chapter 05 §6.9). The wait is now six
  minutes, fixed, whatever the configuration (`IC_MAX_REPLY_WAIT_MS`);
  `GlobalOptions::reply_wait_ms` may shorten it, the application's
  choice, and a longer value counts as six minutes. Scans wait the
  same six minutes, and their own `timeout_ms` gives up sooner.
  `ClusterConfig::reply_wait_ms` and its two-minute floor are gone;
  the two parameters are still decoded. Tests: a unit test of the
  wait an option gives; the `timeout` group keeps its one-second wait.
  Both pass (2026-10-22).

### 11.4 From the training (2026-10-23)

Writing a training course from the code, against the docs, found where
the two disagreed; what followed from those places is here too.

- 41 places where a document said other than the code (the training's
  notes, by module), and nine more found on the way, are corrected in
  the docs and in comments: the crate layering, the mutex levels, the
  receive path and its pages, where a coordinator record is taken, who
  writes a socket, the executor's loop, read-ahead, the errors the C
  header lists for its calls, and others. The header gains a
  `#define` for 7136 (`IC_ERROR_NODE_NOT_READY`). Eight threads read
  7.4 to 8.9 million rows a second on the Mac, as chapter 12 measured
  (the author, 2026-10-23).
- A stale id is never followed (the author, 2026-10-23; chapter 04,
  "Ids"). Ids were 32 bits, an 8-bit generation, so that an id kept
  across 255 reuses of its slot named whatever held it. They are now
  64 bits, a 24-bit index and a 40-bit generation, and a slot whose
  generation would wrap is retired (`ic_util::ptr_array`). Each batch
  of a scan has an id of its own, so one handed back names nothing;
  the executor's read-ahead hands back the batch it held by that
  batch's id. The wire is unchanged: a signal carries a 32-bit word
  made from an id. The C ABI changed with it: `IC_QUERY_ID`,
  `IC_TRANS_ID` and `IC_SCAN_ID` are `uint64_t`, `IC_NO_TRANS` is 0,
  and `ic_scan_batch_scan(batch)` became
  `ic_apid_scan_batch_scan(conn, batch)`; programs built against the
  earlier header are to be built again. Tests: unit tests of a stale
  id over a thousand reuses, of retirement and of the wire word, of
  read-ahead's held batch; the C API's stale-id test reuses a freed
  query's slot 300 times.
- A transaction id counts in 38 bits, all those below the node's and
  the thread's (the author, 2026-10-23; chapter 05 §17.12), where it
  counted in 32: a thread's block makes the same id again only after
  2^38 transactions.
- The decoders of what arrives from the network are fuzzed (chapter
  08, "Fuzzing"): `ic_port::fuzz`, a runner with no crate beyond std,
  and nine `fuzz_` tests over the decoders of `ic_signals`, `ic_apic`,
  `ic_protocol` and `ic_apid`, run by `cargo xtask fuzz` with overflow
  checks on. Reading them for it found five inputs a data node or a
  management server could send that would panic or overflow, now
  refused: a `SCAN_CONF` count its entries cannot hold, reserved for
  before; column sizes past 32 bits, and any column larger than the
  largest row, 18 000 words (chapter 05 §13); a heartbeat interval
  times ten; node counts in a configuration that add up past 32 bits;
  and a management server's content length, for which the whole was
  reserved before a byte came. Each has a unit test. A message longer
  than the largest a data node sends is still taken, up to the 65 535
  words its length field holds.
- `scan_a_connection_freed_while_a_record_is_asked_for_gives_it_back`
  (§11.3) failed in a whole run and passed alone (2026-11-04): data
  node 1 listed a record (objid 3047, state 7, no operations, transid
  count 1 of block index 0) under node 228's block 0x8000 after the API
  node that used it had gone and node 228 had been handed out again.
  The data nodes' failure handling is to clean up an API node's records
  before its node id is used again (the author, 2026-11-04), so this is
  a RonDB bug to report. The record is the only one of a set of 2 048
  at instance 1 (objid 1000 to 3047) ever written; the rest are idle in
  state 7, their fields never set. The test keeps its check, and now
  also fails, naming the cause, when anything is listed for its block
  reference before its connection asks for anything.
- A record gone with its link frees its place in the connection (the
  author, 2026-11-04; chapter 02, "A record gone with its link"):
  before, a record lost when its link went kept its place for as long
  as the connection lived, so the list of records grew with each link
  lost. A poll now frees the places of records whose link had gone
  before it took its inbox and that nothing holds; the next record
  allocated takes one. For that, the receive thread posts what a link
  brought before it says the link is down, and a node's link
  generation is read with acquire ordering. Freeing, giving back and
  losing a record check its link and release id as well as its place.
  Unit tests: a place taken again, a link gone, when a place is free,
  free records of a link gone.
- Tests: to be run, with the fuzz targets.

### 11.5 Refusal codes of the application's own (2026-11-23)

Asked for by an early application: "Refusal codes of our own, and more
than one in a program: a hot-path program of ours refuses with 6001 or
6002 depending on which test failed." Until now a program had one
condition, whose one `REFUSE` the library stamped with 626 or 6000 as
the operation's abort option had it, so an application learnt only that
the row had missed the condition. The reference's programs exit with a
code wherever they like, any number of times, and keep 6000 to 6999
for it (chapter 05 §9.4).

- Checks on the builder: `refuse_unless(cond, code)`, any number, each
  with a code from 6001 to 6999, made in the order given before the
  condition and the assignments (chapter 04, "Conditions and
  assignments"; `ic_program_refuse_unless` in C, with
  `IC_NDB_ERROR_OWN_FIRST` and `IC_NDB_ERROR_OWN_LAST`). The compiler
  gives each a `REFUSE` of its own after the rest of the program, whose
  code is kept as the program goes out.
- The operation fails with the check's code under either abort option;
  the option alone decides whether its transaction goes with it.
- A scan refuses a program with checks, on a connection and as a
  shape: the code would end the scan.
- The error table classes 6001 to 6999 as the application's program's
  own, permanent, where they were unknown codes, classed as internal.
- Tests. Unit: the words of two checks, a check before a condition
  with each of the operation's codes, the codes refused, the scan's
  refusal, the class of the range. Integration, the `refuse_` group:
  an update that misses the first check, the second, both, and neither,
  aborting on error and ignoring errors, beside a plain update in the
  same transaction; a row that is not there, still 626; reads and
  deletes; a scan's and a scan shape's refusal; four updates in one
  request through an executor, each saying its own, and one that
  aborts. The C API's program test does the same through the header.
- After a review the same day: a live test of a check before a
  condition (the check's code under either abort option, 6000 or 626
  for the condition, the update where both hold); a program too long is
  called too long (`IC_ERROR_CONDITION_TOO_COMPLEX`) also where one of
  its jumps is too far, which said `IC_ERROR_RECORD_SIZE_TOO_BIG`
  before, with a unit test at the limit; 886, the data node's limit on
  what a program runs on a row, is in the error table and the user
  guide (chapter 10, decided 2026-12-11).
- The `conditional_update` example, in Rust and in C, takes an amount
  from a row only if it is the caller's and holds enough, and is told
  6001 or 6002.
- Not in it: exits on any branch of a program, as the reference's
  programs have them, and the instructions such programs use besides
  (the operation's type, the interpreter's outputs); those stay with
  the full interpreter, below. Three questions it raised are open
  (chapter 10): whether 6000 is the application's too, checks on a
  scan, a `refuse_if`, and programs that run past the data node's
  limit.

### 11.6 Programs written an instruction at a time, with loops (2026-11-24)

Asked for after 11.5: the reference's programs loop, and use more of
the data node's instructions than ours write; loops first, the
instructions after.

- `ProgramWriter` takes jumps backwards once told to
  (`allow_backward`): bit 31 and the distance (chapter 05 §9.4). The
  compiler of conditions does not tell it, and a jump backwards there
  is still its own mistake. A jump to itself is refused for all.
- `InstructionBuilder` (`ic_apid::instructions`; chapter 04,
  "Instructions"): registers by number, labels, jumps either way on
  registers, the columns read and written, the inputs, `accept`,
  `refuse` and `refuse_with`. It gives a `Program`, so nothing changed
  in queries, scans, shapes or the executor.
- C: `IC_INSTRUCTION_BUILDER`, `IC_PROGRAM_LABEL`, the
  `ic_instructions_` functions, `IC_PROGRAM_REGISTERS`,
  `IC_NDB_ERROR_PROGRAM_NULL_REGISTER` and
  `IC_NDB_ERROR_PROGRAM_TOO_LONG`.
- What the data node runs on a row was measured, and the 8000 written
  in 11.5 from the error's text put right: about 16 000, some
  instructions for more than one (chapter 05 §9.4). 886's text of ours
  no longer says a number.
- Tests. Unit: a jump backwards' word, one too far back, one to
  itself; a loop's words; the loop run on the model of the
  interpreter, which now jumps backwards, says the code a program
  refuses with and ends one that runs too long; what the finish
  refuses; the length. Integration, the `loop_` group: an update that
  multiplies by adding, with a NULL, a negative count and its code, a
  loop that runs too long under each abort option, the count from an
  input, 3000 turns and 5000; a scan filtered by the loop, and ended
  by a row whose loop runs too long. The C API's program test writes a
  loop through the header.
- Not in it: column tests in this builder, and the instructions the
  writer does not write. The bitwise ones are next, for both builders
  (11.7), and the column tests came in 11.13.

### 11.7 Bitwise values and instructions (2026-11-24)

The first of the instructions after the loops.

- `ProgramWriter` writes `SHIFT_LEFT`, `SHIFT_RIGHT`, `BIT_AND`,
  `BIT_OR`, `BIT_XOR` and `BIT_NOT`, and the five that take the field
  for their second value (`BitOp`, `bits`, `bits_imm`, `bit_not`;
  chapter 05 §9.2).
- `ProgramBuilder`: the values `bit_and`, `bit_or`, `bit_xor`,
  `bit_not`, `shift_left` and `shift_right`, compiled as sums are.
- `InstructionBuilder`: the same on registers, each two-valued one
  with an `_integer` form.
- C: `ic_program_bit_and` and the like, `ic_instructions_bit_and` and
  the like, `IC_NDB_ERROR_PROGRAM_SHIFT` (891), which is in the error
  table.
- Tests. Unit: the words of each; each value and each instruction on
  the model of the interpreter, which runs them now; a loop that
  counts the bits set; a count of bits that is none, at the finish and
  as the model's 891. Integration, the `bits_` group: each value
  assigned for a positive and a negative row and a NULL, with
  integers in the instructions, an unsigned column shifted right, a
  count of 64 from a row (891), a scan filtered by a mask from an
  input; the loop that counts bits, and every instruction on
  registers in one program. The C API's program test builds both kinds
  through the header.
- Not in it: multiply, divide and remainder, which are as near and
  not asked for (11.8 has them).
- After a review the same day:
  - a shift is worked out also where its answer is known without it
    (`is_not_null` of a value never NULL, a comparison with a NULL
    constant), so a count that is none fails the finish or the
    operation there too; before, the shift and its input were left
    out;
  - a label carries its builder's mark, so another builder's label of
    the same number is refused, where it was taken for ours;
  - the user guide says that the count's sign decides a shift right
    as the value's does, seen live;
  - the test of 11.5 for a program too long with a jump too far did
    not tell the two orders apart, since 11 000 checks are found too
    long while they are compiled; it is now 8000 checks known to hold
    and 8300 comparisons, which says `IC_ERROR_RECORD_SIZE_TOO_BIG`
    with the old order;
  - chapter 08's `cargo test` line for the integration tests has
    `--test-threads=1`, as the xtask runs them: tests share their
    tables.

### 11.8 Products, divisions and what is over (2026-12-01)

What 11.7 left as near and not asked for; asked for since.

- `ProgramWriter` writes `MULTIPLY`, `DIVIDE` and `REMAINDER`, and the
  three that take the field (`MathOp`, `math`, `math_imm`; chapter 05
  §9.2). A divisor of 0 in the field fails the finish.
- `ProgramBuilder`: the values `multiply`, `divide` and `remainder`,
  compiled as the bitwise ones are; an integer that fits the field
  stands in the instruction, on either side of a product, and a
  division by an integer of 0 fails the finish.
- `InstructionBuilder`: the same on registers, each with an `_integer`
  form.
- C: `ic_program_multiply`, `_divide`, `_remainder`;
  `ic_instructions_multiply`, `_divide`, `_remainder` and each with
  `_integer`; `IC_NDB_ERROR_PROGRAM_OVERFLOW` (854) and
  `IC_NDB_ERROR_PROGRAM_DIVISOR` (887), both in the error table now.
- A sum can fail too: the data node says 854 of one that does not fit
  64 bits, seen live. So `add` and `subtract` are values that can
  fail, as a product and a division are, and are worked out where
  their answer is known without them; 11.7's review had them left
  out. The model of the interpreter says 854 of them.
- Tests. Unit: the words of each; each value and each instruction on
  the model, with a divisor of 0 (887), what does not fit (854) and an
  integer of 0 at the finish; a division, a product and a sum whose
  answer is not needed. Integration, the `math_` group: each value
  assigned for a positive and a negative row and a NULL, with integers
  in the instructions; an unsigned column halved and what is over of
  it; an unsigned value with a signed one below 0; the greatest
  unsigned value doubled and the least signed one divided by −1 and
  less 1 (854), a sum of two registers and each `_integer` form that
  does not fit; a divisor of 0 from a row and from an input (887);
  both codes on an operation that ignores errors, whose transaction
  commits with the row as it was; a
  scan filtered by what is over, and ended by a divisor of 0; a loop
  that adds a number's digits, and every instruction on registers in
  one program. The C API's program test builds both kinds through the
  header.

### 11.9 LIKE and NOT LIKE (2026-12-03)

The third thing asked for with the codes of 11.5 and the bitwise AND
of 11.7.

- `ProgramWriter` had the two comparisons, marked for later, and a
  column test that takes any value; nothing new in it.
- `ProgramBuilder`: the conditions `like(a, pattern)` and
  `not_like(a, pattern)`, each one column test with the pattern bare
  (chapter 05 §9.3). The column is of characters or of bytes, the
  pattern not empty.
- `InstructionBuilder`: `jump_if_like(column, pattern, to)` and
  `jump_if_not_like`, its first tests of a column; a NULL goes on.
- C: `ic_program_like`, `ic_program_not_like`,
  `ic_instructions_jump_if_like`, `ic_instructions_jump_if_not_like`.
- Tests. Unit: MySQL's words for `name LIKE 'r1%'` (chapter 05 §9.6),
  NOT LIKE, the two in an OR, and by instructions, with a column on
  disk; a column of
  integers, a value that is no column, no pattern and one too long at
  the finish. The model of the interpreter has no characters and runs
  none of them. Integration, the `like_` group: thirty-five patterns over a
  `VARCHAR`, a `CHAR`, a `VARBINARY`, a long `VARCHAR`, a `BINARY`, a
  long `VARBINARY`, the collation a table has when none is named
  (`utf8mb4_0900_ai_ci`) and a latin1 column with a pattern in
  latin1, one ending in the escape character among them, each as LIKE
  and as NOT LIKE, by both builders, on a scan, the rows compared with
  those MySQL finds: `%`, `_`, each escaped, a character of two bytes,
  a collation without case or accents, a `CHAR`'s spaces, NULLs and
  empty values; a LIKE with AND, OR, NOT and IS NULL; an update guarded
  by a LIKE and checked by one with a code, and by instructions with a
  code for a NULL. The C API's program test scans with both.
- Not in it: an escape character of the caller's choosing, which the
  data node does not take; an empty pattern; the other column tests in
  the `InstructionBuilder`.

### 11.10 A register copied, and compared with a small integer (2026-12-03)

The first of three phases that give the `InstructionBuilder` what the
reference API's builder has.

- `ProgramWriter`: `jump_if_imm`, instructions 76 to 81.
- `InstructionBuilder`: `copy(dest, src)`, which is `add_integer` of
  0 as the reference has it, and `jump_if_integer(cmp, reg, value,
  to)`, the integer 0 to 63.
- C: `ic_instructions_copy`, `ic_instructions_jump_if_integer`.
- Tests. Unit: the words; each comparison on the model, a NULL, an
  integer of 64 at the finish. Integration, `reg_`: a copy of a
  value, a NULL and an unsigned value; sixteen comparisons, signed
  and unsigned; a NULL (878).

### 11.11 Memory read (2026-12-03)

- `ProgramWriter`: 47 to 56, 59, 60, 62, 113 to 120, 124 and 125
  (`MemWidth`; chapter 05 §9.2).
- `InstructionBuilder`: `read_column_to_memory`, `read_column_part`,
  `load`, `load_at`, `store`, `store_at`, `store_register`,
  `copy_to_memory`, `zero_memory`, `load_size`, `store_size`, the
  widths a `MemoryWidth`.
- C: a function for each, `IC_MEMORY_*`, `IC_PROGRAM_MEMORY`, and the
  codes 875 and 877, in the error table now.
- The model of the interpreter has a memory, and says of each
  register whether it is unsigned; it does not read a column into
  memory, having no bytes for one.
- Tests. Unit: the words; every width loaded and stored, by a place in
  the instruction and in a register; the register's kind (878); a
  length; zeroing; places past the end (877); the builder's checks.
  Integration, `mem_`: the size of five kinds of column read whole,
  empty and NULL; their bytes by every width; parts, at the start,
  within, over the end and past it; bytes copied, zeroed, stored and
  loaded; the kinds; places that are none; a scan filtered by a byte;
  a loop that adds a column's bytes.
- Found: a part of a column with length bytes is read from the
  column's first byte (chapter 05 §9.2). The test says so when it
  sees it, and when it no longer does.

### 11.12 Memory written to columns (2026-12-03)

- `ProgramWriter`: 57, 58 and 122.
- `InstructionBuilder`: `write_column_from_memory`,
  `append_column_from_memory`, `write_column_part`.
- C: a function for each, and the codes 829, 841, 842 and 843.
- Tests. Unit: the words; that each makes the program one that
  writes, and a column on disk one that reads the disk. Integration,
  `mem_`: a column of one length byte, of two, of a fixed size and an
  integer written whole; to its last byte, and one more (842); made
  NULL; copied from another; an append to each kind of length, twice,
  to the column's last byte, to a column of a fixed size (841), of
  nothing (843), to a NULL (829); a part written over the start and
  over the end. The C API's program test reads, stores, appends and
  writes a part through the header.
- Found, twice, by a test that stopped both data nodes of the
  cluster: an append past the column's size is taken, and a part
  written into a NULL column stops the commit (chapter 05 §9.2;
  chapter 10, decided 2026-12-11).
  Neither is tried any more, and the user guide warns of both.
- Not in it: the reference API's conversions between numbers and
  text, its searches and its sort.

### 11.13 Columns compared by instructions (2026-12-03)

What the `InstructionBuilder` lacked beside the other builder: a
comparison of a column no register holds, a string, a decimal, a
date. The instructions were the `ProgramWriter`'s already (23, 24, 25
and 27), and the other builder's conditions are made of them.

- `InstructionBuilder`: `jump_if_column(cmp, column, rec, row, to)`,
  `jump_if_columns(cmp, a, b, to)`, `jump_if_column_null`,
  `jump_if_column_value`. A NULL goes on.
- `program.rs`: the value of a record's row and the test of one type
  are functions both builders use.
- C: `ic_instructions_jump_if_column`, `_jump_if_columns`,
  `_jump_if_column_null`, `_jump_if_column_value`.
- Tests. Unit: the words; each comparison on the model, below, the
  same and above, with a value and with a column; a NULL on either
  side; a loop with one in it; a column on disk; what the finish
  refuses. Integration, `col_`: a scan by each of the six comparisons
  of INT, TINYINT, BIGINT UNSIGNED, VARCHAR by a collation, CHAR,
  VARBINARY, DECIMAL, DATE, DOUBLE and a VARCHAR of two length bytes
  with a row's value, the rows MySQL finds, and the other builder's
  condition the same; two columns; NULL and not; three tests in one
  program; an update whose loop compares a string on each turn. The C
  API's program test compares through the header.
- Not in it: a column compared with a parameter (the reference's
  `branch_col_eq_param`, which its pushed joins fill and an
  application does not), and the tests of a column's bits against a
  mask (11.14).

### 11.14 The bits of a BIT column (2026-12-03)

The reference's four tests of a BIT column against a mask, in both
builders. The data node has them for BIT alone; an integer column's
bits go through a register, there as here.

- `ProgramWriter`: comparisons 8 to 11 of the column test.
- `ProgramBuilder`: `bit_test(test, a, mask)`, a condition, `BitTest`
  its four tests; `not` and the NULL rule as for a LIKE.
- `InstructionBuilder`: `jump_if_bits(test, column, rec, row, to)`.
- C: `ic_program_bit_test`, `ic_instructions_jump_if_bits`,
  `IC_BITS_ALL_SET`, `_NOT_ALL_SET`, `_NONE_SET`, `_ANY_SET`.
- Tests. Unit: the words, bit 15 among them; each test and NOT of it
  on the model, with all, some and none of the mask and a NULL; a
  NULL mask; an OR with `is_null`; the bits past the column's last
  put out; what the finish refuses. The tests' table has a BIT(12)
  for it. Integration, `bit_`: BIT(5), BIT(33), BIT(40) and BIT(64),
  each row's value a mask in turn, the four tests by an instruction,
  as a condition and under NOT, the rows MySQL finds; a test joined
  with another term and with a NULL told apart, in both builders. The
  C API's program test tests bits through the header.

### 11.15 A fragment's last row (2026-12-03)

The reference's `interpret_exit_last_row`: a row passed as the last
of its fragment, which the scan reads no further. The writer had the
word; no builder offered it.

- `InstructionBuilder`: `accept_last()`, an ending.
- `ProgramBuilder`: `stop_after(cond)`, one for a program, tested
  where the program would accept: an `ACCEPT_LAST` the condition jumps
  over where it is false or unknown. The reference's scan filter has
  no such thing.
- `Program::stops()`; a continuous scan refuses such a program when it
  is started (`IC_ERROR_NOT_SUPPORTED`), since RonDB 26.10 aborts the
  data node on one (chapter 05 §9.4).
- C: `ic_instructions_accept_last`, `ic_program_stop_after`,
  `ic_program_stops`.
- Tests. Unit: the words of both builders; the condition tested only
  once the row has passed; one that is always unknown; a second
  refused. Integration, `last_`: a table of one partition and one of
  as many as the cluster gives, 200 rows each; a table scan as a
  committed read and under shared and exclusive locks, by both
  builders, no more last rows than fragments and no row after a
  fragment's last; the primary key's ordered index, every id below
  the first to stop and then one for each fragment; a row the filter
  refuses stopping nothing; a NULL stopping nothing; the continuous
  scan refused; a key read and a key update taking the word as an
  `ACCEPT`. The C API's program test stops a scan through the header.
- Not in it: stopping the whole scan at one row, which the data node
  does not do; the application counts the rows and closes the scan.

### 11.16 Outputs (2026-12-03)

The reference's `write_interpreter_output` and its pseudo columns for
reading the outputs: a program gives up to 16 numbers back to the
operation that ran it, a key operation or each row of a scan.

- `ProgramWriter`: `write_output` (123), `output_reads_into`,
  `split_outputs`.
- `ProgramBuilder`: `output(n, value)`, worked out before the
  assignments. `InstructionBuilder`: `write_output(n, reg)`.
  `Program::outputs()`.
- An operation with such a program reads every output it writes, in
  front of its row: a read and a scan among their reads, an update and
  a delete after the program. `ApidQuery::output`, `KeyOp::output`,
  `ApidConnection::scan_output`, `ScanReader::output`.
- C: `ic_program_output`, `ic_instructions_write_output`,
  `ic_program_outputs`, `ic_apid_query_output`, `ic_apid_scan_output`,
  `ic_request_output`, `ic_scan_reader_output`,
  `IC_NDB_ERROR_PROGRAM_OUTPUT`.
- Tests. Unit: the word, the reads and the split; both builders'
  words, the outputs before the assignments, what the finish refuses.
  Integration, `out_`: a key read by both builders, with an input and
  a negative value; a row the program refuses; an update with and
  without reads after; a delete; 946 and 878; a table scan in small
  batches, an ordered index scan, ranges with their numbers, a scan
  ended by 946; a reader unordered, ordered and continuous; key
  operations of a request. The C API's program test reads outputs of
  an update and of a scan through the header.
- Not in it: choosing which outputs an operation reads, which the
  reference's application does by naming the pseudo columns; ours
  reads all the program writes. Outputs on a takeover, which runs no
  program (through a unique index since 11.18).

### 11.17 Programs on a write (2026-12-04)

The reference's interpreted write and its `OO_INTERPRETED_INSERT`: a
write runs a program on the row it finds and, where it asks, on the
row it inserts. A plain insert takes no program there either.

- `ProgramWriter`: `load_op_type` (61). `KeyOpFlags::program_on_insert`,
  bit 27 of the request.
- A write is allowed what an update is: a program with a condition,
  assignments, outputs, and reads after. Its values go after the
  program with their key columns. `WriteKeyArgs::program_on_insert`,
  `KeyOp::set_program_on_insert`, for a write with a program only.
- `InstructionBuilder`: `load_op_type(reg)`. `ProgramBuilder`:
  `inserts()`; `assign_if` on a column more than once.
  `IC_OP_TYPE_INSERT`, `IC_OP_TYPE_UPDATE`.
- A write that inserted without its program brings no row back: no
  outputs, nothing read after, and no error.
- C: `program_on_insert` of `IC_WRITE_KEY_ARGS`,
  `ic_request_set_program_on_insert`, `ic_instructions_load_op_type`,
  `ic_program_inserts`, `IC_OP_TYPE_INSERT`, `IC_OP_TYPE_UPDATE`.
- Tests. Unit: the instruction's word and the request's bit; both
  builders; a write's section with its key columns; a column assigned
  under two conditions. Integration, `wr_`: a write on a row that is
  there, with reads after, a refusal and a condition; on a row that
  is not, without the flag (inserted, the program left out, nothing
  read back) and with it (the type, a default and a NULL read, outputs
  and reads after, a refusal that leaves no row); both builders; what
  the define refuses; a request's operations through an executor. The
  C API has a test of its own for the same through the header.
- After the review (2026-12-04): a write without `program_on_insert`
  refuses a program with constants written after it, which an insert
  would take with the program left out. A key operation's code leaves
  out the condition `stop_after` gave (11.15), which could fail it;
  `Program::key_code_into`. Outputs (11.16) are an operation's only
  once its whole row is read, and a request run again shows none of
  its last run's. A `Label` (11.5) carries its builder's 64-bit
  identity beside the 16-bit mark, which builders share after
  65 534 of them; the C API's number keeps the mark alone.
- `refuse_if(cond, code)` (2026-12-11, was Q20): a check of 11.5 that
  refuses where its condition is true, its jump taken on true where
  `refuse_unless` takes it on not true; `ic_program_refuse_if` in C.
  A row whose condition is unknown passes it, seen on a NULL column
  on the cluster.
- Not in it: a program on a write through a unique index, which the
  reference refuses too, or of a row with blob values, which runs no
  program. The instructions that work in memory were left untested on
  a new row's columns then, and tried on 2026-12-16: the reads and a
  whole column written work there, an append is refused by the data
  node with 888, and a part written was left alone, since a new row's
  column is mostly NULL and that write to a NULL column stops the
  data nodes (chapter 05 §9.6, the integration test
  `wr_memory_instructions_work_on_the_row_a_write_inserts`).

### 11.18 Programs through a unique index (2026-12-16)

The reference's interpreted update and delete through a unique index,
and with its record interface a read: ours refused every program on a
unique query, since 9.1, "for later".

- Decided with the author (2026-12-16): as the reference has it, an
  update and a delete; a read with them, which its record interface
  takes; a write stays refused, which it refuses.
- As built: the refusal is taken out of the definition of an operation
  and out of `OpShape::with_program` and `reading_after`; nothing else
  changed, since the request through an index already took the
  interpreted section a key request has, and the coordinator passes
  the flags word and the section on to the operation on the table
  (chapter 05 §6.8). Reads after an update go with it, with a program
  or without.
- A program that assigns an indexed column is taken, where an update's
  own value for one is refused (6.5, Q12): the data node makes the
  assignment and keeps the index, seen live.
- Tests. Integration, `uidx_`: an update through an index with checks,
  an output and reads after, under both abort options, a NULL, a key
  not there, a condition, and a write refused; a read of each kind and
  a delete with a condition and an output; an executor's request of
  updates and a delete; a program that moves the row in the index, and
  893 for a value taken. The C API has a test of an update and a
  delete on a connection and an update through an executor.
- Not in it: a write through an index; a row with blob values.

### 11.19 Codes of our own, and 6000 the application's (2026-12-16)

The library took 6000 for a missed condition in 9.1, the first of the
range the reference keeps for an application's programs, and gave the
application 6001 to 6999 in 11.5. The reference leaves all of the
range to the application, so a program brought over had its 6000 to
renumber, and one code of ours stood among the application's.

- Decided with the author (2026-12-16): a range of iClaustron's own
  that RonDB uses nowhere. What is taken was read from the 26.10.1
  tree (chapter 05 §10): the 7000s hold nothing but two of a data
  node's reasons to stop, 7200 and 7400. So 7000 to 7499 stay the
  library's own errors, which are 7000 to 7166 and never those two,
  and 7500 to 7599 is kept for the codes the library puts in a
  program and a data node gives back.
- As built: `IC_REFUSE_CONDITION` and C's `IC_NDB_ERROR_CONDITION` are
  7500; `IC_REFUSE_OWN_FIRST` and `IC_NDB_ERROR_OWN_FIRST` are 6000;
  `ic_port::err::IC_FIRST_REFUSAL` and `IC_LAST_REFUSAL` name the
  block, and a test holds `IC_LAST_ERROR` below it. 7500 is in the NDB
  error table as 6000 was, the application's error, permanent.
  Wherever an earlier section of this chapter says 6000 for the
  library's refusal, it is 7500 now, and 6001 to 6999 is 6000 to 6999.
- Seen first: the data node gives back a code outside 6000 to 6999
  as it is, on every kind of key operation, by primary key and
  through a unique index, under both abort options.
- A program built against an earlier header that compares an error
  with the number 6000 must compare with `IC_NDB_ERROR_CONDITION`; by
  name it needs only to be built again, as 1.2.1 asks of every C
  program.
- Tests. Unit: the error table and the block; what a check's code may
  be, 6000 and 6999 taken, 5999 and 7500 refused. Integration,
  `refuse_a_check_may_say_6000_and_a_missed_condition_says_7500`, and
  every test of a missed condition, which now expects 7500.

## Phase 12 — BLOB, TEXT and JSON (about 7 weeks)

Planned with the author on 2026-11-11, from the author's model of how
the reference keeps a blob column (chapter 05 §6.10): BLOB, TEXT, JSON
and GEOMETRY columns, read and written whole, by primary key and
through a unique index, in the three ways a program runs key
operations: on a connection, through an executor, and with the
synchronous helpers. Only the second version of the blob layout. Scans
of such columns stay later.

Phase 12 is built on `trunk` alone, not on `1.0.0`, and is released
from `trunk` as 1.1.0, blob support for key operations (the author,
2026-11-11). `1.0.0` is released and takes no further changes, fixes
included; the branch `1.1.0` is made from `trunk` once blob handling is
ready to release (the author, 2026-11-12). It was made, and 1.1.0
released from it, on 2026-11-13. What the review of it found (12.10)
and what followed (12.11) is released as 1.1.1, from a branch of its
own made from `trunk` (the author, 2026-11-16).

### How each operation goes

The author's rules (2026-11-11): an insert is one round trip in one
transaction. A write reads the main row as it writes it, and cannot
commit in that round, since the old value's surplus parts may need
deleting; an update goes as a write and fails if the row is missing. A
delete first reads the main row with an exclusive lock, then deletes
everything in one round trip. A locked read takes two rounds without
parts and three with them; a committed read locks the main row, reads
the parts and unlocks it.

What the plan asked, as the author answered it the same day:

1. **Parts are written in the second round**, with the deletes, never
   beside the main row in the first. Operations on different rows of
   one batch run in no set order, and two transactions' batches
   interleave at the data node, so a part written in the first round
   could be locked before its main row: two writers of one row would
   then wait for each other until the deadlock timeout (266). The
   second round is there anyway for the deletes and the commit, and an
   update that fails sends no part data.
2. **Parts are read with a simple read**: each part's lock is taken and
   let go of in the read itself. The main row's lock does not fully
   protect the parts, since a data node commits each row of a
   transaction on its own, and a committed read of a part could see a
   writer's new part beside the old main row.
3. **The commit rides on the last round.** A transaction asked to commit
   holds the commit until each of its BLOB queries has sent its last
   round, and sends it with that round.
4. **A committed read reads the main row committed first**: one round
   when the whole value is inline, which is the common case. A value
   with parts takes three: the main row read again with a shared lock
   and its lock reference, then the parts, with the commit; in a
   transaction left open the unlock follows them, in a round of its
   own that is not waited for. A flag on the query, `blob_lock_first`,
   takes the lock in the first round instead: two rounds whatever the
   value. The committed read first is only for a read that is its
   transaction's only operation; in a transaction with other rows a
   committed read always takes the lock first (the author, 2026-11-12,
   in 12.5).
5. **At most 1 MiB of part data per BLOB query in a round**
   (`GlobalOptions::blob_round_bytes`); a larger value goes on in
   further rounds, the commit with the last.
6. **An insert ignores errors only when asked to**, by its abort option
   (`WriteKeyArgs::abort_option`, `IC_WRITE_KEY_ARGS`, an executor's
   `KeyOp`), whose default for an insert is to abort on error: one
   round. One that ignores errors takes two (below the table).
7. **Through a unique index**, which a BLOB table seldom needs to be
   fast: the first round reads the row's primary key through the index
   with the lock the operation takes, the heads and inline bytes beside
   it; from the second round on the operation goes by primary key, its
   head read done. A read through an index always locks (chapter 05
   §6.8), so a committed read that way holds its shared lock to the
   commit, as it does today.

Round trips. **+C** marks where the commit rides when the transaction
commits; *n* is the new value's number of parts, *old* the old value's.

| Operation | Round 1 | Round 2 | Round 3 | Open transaction | Committing |
|---|---|---|---|---|---|
| Insert | main insert (head and inline) and every part written, +C | | | 1 | 1 |
| Insert that ignores errors | main insert (head and inline) | every part written, if the row went in, +C | | 2 | 2 |
| Write | head read, exclusive, errors ignored; main write | parts 0..n−1 written, n..old−1 deleted, +C | | 1–2 | 2 |
| Update | as a write, the head read with the update's abort option | as a write, +C | | 1–2 | 2 |
| Delete | head read, exclusive, of every blob column | main delete, every part deleted, +C | | 2 | 2 |
| Locked read | main read with the lock asked for | parts read, +C | | 1–2 | 2 |
| Committed read | main read, committed, +C | main read, shared, with its lock reference | parts read, +C; else the unlock after them | 1 or 3 | 1 or 3 |
| Committed read, `blob_lock_first` | main read, shared, with its lock reference | parts read, +C; else the unlock after them | | 1–2 | 2 |

- **A part is always written with the write operation** (type 4), an
  insert's parts too, as the reference does (seen 2026-11-12; the
  author, the same day). It costs what an insert costs, and a part left
  behind as an orphan, by a write racing an insert (below), is written
  over, where inserting it would fail with 630 and roll the
  transaction back.
- Where the old and the new value both fit inline, a write has nothing
  for round 2 while the transaction stays open; a committing one sends
  its commit alone there. So does a locked read whose value is inline.
- A column with no parts table (part size 0, MySQL's TINYBLOB and
  TINYTEXT) is a plain column: its operations take one round with no
  head read, and a value past the inline size is refused with 4266.
- A write whose head read found no row deletes no part: a row
  inserted between the head read and the write may then leave its
  parts past the value's length, never read (the author, 2026-11-12;
  chapter 10). With the query's `blob_probe` flag such a write deletes
  part *n* in round 2 as well, ignoring the error, and if that part was
  there, the deletes go on in further rounds until one is missing; a
  round with such a probe is not the last, so its commit comes a round
  later.
- An update or a delete of a row not there fails in round 1, as it
  would without blobs, and sends nothing more.
- A committed read's commit rides on round 1 only when no other BLOB
  query of the transaction plans another round. If its value then has
  parts, rounds 2 and 3 go in a transaction of the driver's own, which
  it opens and commits; the program's transaction ends only after it.
  While the program's transaction stays open, they go in that one.
- **Lock order.** Every operation locks the main row before any of its
  parts. Inserts are the exception, since no one else can lock a row
  that is not there yet. Head reads are exclusive, where the reference
  reads shared and upgrades with the write, and two writers that both
  hold the shared lock then deadlock.
- **The unlock** goes only while the transaction stays open, and is not
  waited for: the query completes with its parts. It goes in a round
  of its own, once the last of the parts is back: operations on
  different rows of one batch run in no set order (item 1), so an
  unlock sent beside part reads could let the main row go before they
  run, and one sent with the first of several rounds of parts did let
  it go before the later ones (12.10). A read that failed with its
  lock taken lets it go the same way. Once the commit is asked for,
  the commit unlocks.
- **An insert that ignores errors** (item 6) may find its row there
  already, and then its parts must not go in: written over that row's
  own parts, they would change a value whose head still gives the old
  length, and parts numbered past the old value's would stay behind as
  orphans. So, as
  the reference does it, round 1 sends the main insert alone, and round
  2 its parts, +C, only if the row went in. An inline value has no
  parts, and its insert needs no round 2 while the transaction stays
  open.
- Known and left: an insert racing a write or an insert of the same new
  key can deadlock (266) where it would otherwise wait, since its parts
  go in its first round.

### The driver

One driver, `ic_apid::blob`, in the connection's transaction layer, and
all three models use it:

- the head's encoding and the part arithmetic (chapter 05 §6.10);
- a planner, a pure function from what an operation is and what its
  rounds have returned to the operations of its next round, tested on
  its own;
- each BLOB query's run: its round, what is known of the old and the
  new length, what is left of its budget.

Its operations are not queries the program sees. Head reads, part
reads, writes and deletes, and the unlock each take a slot in the
connection's query table, so that their replies are routed by their
word as any query's are and the transaction counts them as it does
today; the slots are reused from round to round. A part's key is the
main row's key words with the part number after them. A part is packed
straight from the BLOB buffer, and a part read unpacks straight into it
at the part's offset: no row is allocated for a part.

- A transaction counts its BLOB queries that still plan rounds, and
  holds a commit asked for until the last of them sends its last round
  (item 3).
- The poll plans each BLOB query's next round from the replies it took,
  and sends the rounds at its end, as it sends what scans ask for. A
  program that sends once and then polls needs nothing new, nor does
  the executor, which sends only after it admits.
- Two BLOB queries on one row (one table, the same key words) in one
  transaction run one after the other, in the order they were defined;
  others run side by side, so many TEXT rows inserted in one
  transaction still go in one round. A query with no blob value
  defined while a BLOB query of its transaction is at its row waits
  its turn too: that query's main row may be yet to go, as a delete's
  is until its heads are back, and a request packed at once would
  overtake it. Its sections are built when it is defined, and its
  request staged when its turn comes; until then it holds the commit
  as a BLOB query that plans a round does. A query through a unique
  index, and a takeover of a scanned row, name a row not known by its
  key: each waits for every query still running on its table, and
  every later one on the table waits for it (12.10).
- A missing part fails its query with 4267. A part operation always
  aborts on error, so a failed part write rolls the transaction back. A
  rollback drops the rounds not yet sent, and a node lost fails the
  transaction as it fails any. A query that fails once its main row's
  write has gone in rolls the transaction back itself, whatever end
  was asked for: an operation that ignores errors, and a head the
  client cannot read, do not end the transaction at the data node, and
  the row has the new head without its parts (12.10).

### Dictionary and records

- Binding a table binds each blob column's parts table,
  `<database>/def/NDB$BLOB_<table id>_<column id>` (a stored name, as
  `$PK` is), and both are let go of together. The inline size, the part
  size and the stripe come from the column's precision, scale and
  length.
- A blob column is usable if it is of the second version, its stripe is
  0, and its parts table is there or it has none (part size 0), on a
  table neither partitioned by the user nor with a TTL or ring-buffer
  option. Naming another in a record is refused, and a delete on its
  table keeps 7153.
- A blob field in a record takes no room in the row, and has no null
  bit (decided in 12.2, ours to choose): its value, NULL included, is
  its query's, so that a query, an executor's `KeyOp` and `BlobValues`
  take the same calls, and a value and its NULL cannot disagree. The
  offset and null bit a C program gives it are not used.
  `Record::default_for(&table, None)` still leaves blob columns out, so
  a program written before is unchanged and no slower; naming the field
  opts in. Records naming blob fields are taken by key queries, by
  `OpShape` and by the new helpers, and refused by scans, takeovers,
  key records and the helpers there are now.

### The API

The shape is ours to choose (chapter 10, 2026-11-11): each value
belongs to its query, as rows do.

- On a query: `blob(field)`, which gives `Option<&[u8]>`, `None` for
  NULL; `set_blob(field, &[u8])`, `set_blob_null(field)`, and
  `blob_buf_mut(field)` to fill the buffer in place;
  `set_blob_lock_first(bool)` for a committed read (item 4);
  `set_blob_probe(bool)` for a write that finds no row to probe for a
  racing insert's parts (12.4). In C, `ic_apid_query_blob`,
  `ic_apid_query_set_blob`, `ic_apid_query_set_blob_null`,
  `ic_apid_query_blob_buffer`, `ic_apid_query_set_blob_lock_first` and
  `ic_apid_query_set_blob_probe`.
- On an executor's `KeyOp`, the same calls. `define_op` swaps its
  buffers into the pooled query and `complete_op` swaps them back, so
  nothing is copied, and a buffer keeps its capacity, so that a run
  after the first allocates nothing. In C, `ic_request_blob` and its
  setters.
- Synchronous: `key_op::read_committed_blobs` and
  `key_op::write_key_blobs`, given a `BlobValues` holder with the same
  calls, and built on the transaction API as `read_unique_committed`
  is: a query per call, `wait_for_end`, the transaction always closed.
  In C, `IC_BLOB_VALUES` (`ic_blob_values_create`,
  `ic_blob_values_free`), `ic_apid_conn_read_committed_blobs` and
  `ic_apid_conn_write_key_blobs`. `key_op::write_key` deletes from a
  table with blob columns, in two rounds, where it refused with 7153.
- `GlobalOptions::blob_round_bytes`, 1 MiB by default (item 5); in C a
  field appended to `IC_GLOBAL_OPTIONS`, which is read field by field.
- Every C call is an addition and no argument struct grows, since a
  shorter one is refused (§11.2, item 3): that is why the lock-first
  flag is set on the query and not in `IC_READ_KEY_ARGS`. The library's
  major version stays.

### The three models

- **On a connection**: a BLOB query stays sent until its last round,
  then completes once, by its callback or in the executed list.
- **Through an executor**: a request is a transaction and completes when
  it ends, as now; the commit asked for at admission waits inside the
  connection. A request of several rounds counts once towards
  `in_flight`, and the statistics count rounds.
- **Synchronous**: the two helpers above, each a transaction of its own.

### 12.1 The protocol, seen and written down (3 days)

Captures of a MySQL server inserting, updating, replacing, deleting and
selecting TEXT, JSON and LONGBLOB values, at read committed (which it
reads with a shared lock and then unlocks) and with a shared lock, read
with our dissector, which learns the parts tables' requests and the
unlock. Chapter 05 §6.10 completed from them. Exit: every fact of
§6.10 seen on the wire, or marked as not.

Done 2026-11-12. `tools/blob_capture.sh` runs 33 statements against a
cluster started by MTR on fixed ports, each two seconds apart. It
first checks that every data node is started and that the MySQL server
is that cluster's, since a stale management server, and then another
MTR run's on port 13000, had spoiled the first attempts. The dissector
decodes the lock reference and the unlock, and splits a reply's blob
columns from those asked for by bitmap. Every fact of §6.10 was seen
but those listed there as not seen. Two corrections came of it:
the unlock carries neither the dirty nor the simple flag, and the
reference ignores the head read's error before an update and a delete
too, not only before a write.

### 12.2 Dictionary, records, `BlobValues` (3 days)

Exit: unit tests of the head and of the part arithmetic at every
boundary; a table with TEXT, JSON, LONGBLOB, TINYBLOB and a BLOB stored
on disk binds with its parts tables and the sizes MySQL gave them; the
columns that are not usable are refused by name.

Done 2026-11-12, every test passing:

- **Sizes from the dictionary only.** The inline size, part size and
  stripe are the main column's precision, scale and length; a part's
  size is the parts table's data column's, which must equal the main
  column's part size. No size is assumed anywhere in the code; MySQL's
  sizes appear only in the tests, as what a MySQL server is expected to
  have given.
- **Binding** fetches each blob column's parts table with its table and
  checks it: the main key's columns copied in order, then `NDB$PART`
  as a key, `NDB$PKID` and `NDB$DATA` of the column's kind and the part
  size. A parts table is bound as a table of its own, with its hash map
  and its key's collations, and is held by its table's object, not kept
  in the cache under its name: a notice naming it lets go of its table,
  and letting go of a table lets go of its parts tables.
- **Not usable**, and refused when a record names it, with the reason
  in the log: the first version, a stripe, a table not placed by a hash
  map (partitioned by the user), with a lifetime or a ring buffer, a
  parts table missing or not as the column says. The rest of such a
  table binds as before.
- **Records** may name a usable blob field; every operation refuses
  such a record until 12.3, with `IC_ERROR_NOT_SUPPORTED`, and scans,
  after-reads, key records, the helpers there are and the text helpers
  always will. Deletes keep 7153 until 12.4.
- **`BlobValues`**: a record's blob values by position, NULL until set,
  a value too long for a column without parts refused with 4266 when
  set, a buffer to fill in place, cleared with its capacity kept.
- Tests: the unit tests `blob_*` (sizes from a description, the head and
  the arithmetic at every boundary, parts in memory and on disk, a parts
  table that differs, the tables and columns left out, `BlobValues`),
  two in the cache (a parts table let go of with its table) and two in
  records; the integration group `blob`, whose two tests bind TEXT,
  JSON, LONGBLOB, MEDIUMBLOB and TINYBLOB, a BLOB and a TEXT on disk and
  a TEXT under a key of two columns, and refuse a TEXT in a table
  partitioned by range by name: such a table is described as not
  placed by a hash map, as expected.

### 12.3 The driver, and inserts on a connection (1.5 weeks)

The planner, the commit held, the poll sending rounds, part operations
as the connection's own. Exit: values of 0, 1, I−1, I, I+1, I+P and
I+P+1 bytes, 1 MiB and 10 MiB, inserted by us, read back byte for byte
through MySQL; a disk-stored BLOB's last part padded and read back
right; many TEXT rows inserted in one transaction in one round, seen in
a capture.

Done 2026-11-12, every test passing; the hundred rows' one round is
counted by the test, and was seen in a capture on 2026-11-13, inline
and with parts (chapter 05 §6.10, "Our client's rounds, seen"):

- **The planner** (`blob.rs`), pure: a run's first round, and each
  next, part by part and value by value while the round's part data
  stays within `GlobalOptions::blob_round_bytes`, at least one part a
  round; an insert that ignores errors plans no part in its first.
- **The driver** (`blob_run.rs`): part operations are queries of the
  connection's own, over the parts tables, a set per blob field made
  at the query's first execution and kept for the next, never seen by
  the program; a part is written with the write operation, aborting on
  error, packed straight from the value. The query stays sent until
  its last round is done. A round done is planned by the poll at its
  end and sent there, which sends whatever else is defined on the
  connection with it (ours to choose: the staged requests of every
  transaction go together, and a round left for the program's next
  send would stall one that only polls). The query's last round done,
  or an operation failed, it completes at once, as any query does.
- **The commit held**: a transaction counts its BLOB queries that plan
  a round after the one out; a commit asked for goes on the last round
  of the last of them, or alone once none plans one, as when an insert
  that ignores errors finds its row there. A round that cannot be
  defined rolls the transaction back, so that no head is committed
  without its parts. Failures reach the part operations before the
  queries, so that a callback sees its transaction as it would without
  them.
- **The query** holds its blob values (`blob`, `set_blob`,
  `set_blob_null`, `blob_buf_mut`); the main row's head and inline
  bytes go in its insert's column section. Only inserts by primary key
  take blob values; the rest is refused as chapter 04 lists. C refuses
  a record naming a blob field in `ic_apid_query_create` until 12.8
  brings the C calls, and an executor's shape refuses one until 12.6.
- **`conn.blob_rounds()`** counts the rounds sent after a query's first
  (ours to choose: a test can then see that a value takes the rounds
  it should, and an application what its values cost).
- Two BLOB queries on one row in one transaction are not yet put one
  after the other: for inserts it does not matter, since the second
  fails with 630 and its parts never go without its row; 12.4 orders
  them.
- Tests: unit tests of the planner, the head and a part as a write
  carries them, the main key as the parts table's columns, blob values
  in a write, and the commit held; the integration group `blob`, with
  TEXT and LONGBLOB values at every boundary, 1 MiB and 10 MiB, a
  TINYBLOB at its most and a byte over, disk-stored BLOB and TEXT
  with short last parts, a hundred TEXT rows in one transaction and one
  round, inserts that ignore errors with the row there and not, rounds
  in a transaction left open, committed and rolled back, and a TEXT
  under a key of two columns; each read back by MySQL by its length
  and CRC-32. The hundred rows' one round was seen in a capture on
  2026-11-13 (`tools/blob_rounds_capture.sh`).
- First run (2026-11-12): every value read back whole, 10 MiB too, but
  a TINYBLOB of 256 bytes, its column's inline size, which MySQL read
  as its first 255: MySQL's type holds 255. The test now writes 255
  for MySQL to read back, and checks that 256 is taken and read cut.
  The author decided the same day that the MySQL type's limit holds,
  the type told by the column's sizes and any sizes MySQL does not give
  a type counting as LONG (chapter 10): `BlobSizes::max_length`, the
  limit of every write, 4266 past it; a value read is held only to what
  its column keeps. The tests write the most a TINYBLOB and a TEXT hold,
  and are refused a byte more, and the bound columns' limits are
  checked against MySQL's types.

### 12.4 Write, update, delete (1 week)

Exit: a value grown, shrunk, set NULL and set empty leaves exactly the
parts it should, counted by scanning its parts table; a delete leaves
none; writes racing inserts of the same keys leave no part past any
value's length; an update of a missing row fails and sends nothing
more; a data node stopped during large writes leaves no part past any
value's length.

Done 2026-11-12, every test passing, with the probe always on and
again once it became the query's flag:

- **Every request is the driver's.** A BLOB query's main row goes as
  an operation of the connection's own, as its head read and parts do;
  the query itself is defined and sent with its transaction but goes
  on no wire, taking no place in the batch, and completes when its run
  does (ours to choose: a delete's main row goes in its second round,
  and a query waiting behind another on its row sends nothing in its
  first, which the query's own request could not do). The inserts of
  12.3 go the same way.
- **Write and update**: round 1 the heads of the values whose columns
  have parts, read exclusive, a write's ignoring a row not there, an
  update's with its abort option, beside the main row's write; then the
  new parts written and the old ones past them deleted. Old and new
  inline: no round 2, a commit asked for goes alone.
- **Delete**, by a query whether its record names blob fields or not:
  round 1 the heads of every blob column of the table, with the
  delete's abort option; round 2 the main row and every part. A delete
  through a unique index (12.7), of a row taken over from a scan, or on
  a table with a blob column that cannot be used, keeps 7153, and so do
  an executor's (12.6) and `key_op::write_key` (12.6). In C a delete by
  primary key now goes through, the header's text changed with it.
- **A missing row**: an update or a delete aborting on error rolls the
  transaction back in round 1, with 626; one ignoring errors fails
  alone there; neither sends more.
- **Deletes in the budget**: a delete or a probe costs a whole part of
  the round's `blob_round_bytes` (ours to choose: a round holds no more
  operations than a round of writes, whatever is deleted).
- **The probe** of a write that found no row, as chapter 06 says
  above, only with the query's `blob_probe` flag (the author, the same
  day, after the tests had passed with it always on); a probe round is
  never the last.
- **Two BLOB queries on one row** (one table, the same key words) in
  one transaction: the later waits for the earlier's end before its
  first round, and holds the commit meanwhile.
- **The head read's reply** is taken by the run from the operation's
  row (`blob::parse_heads`); a head that disagrees with its column is
  4267.
- Tests: unit tests of the planner (writes, deletes, probes, first
  rounds of each kind) and of the heads' read and parse; integration
  tests in the `blob` group: a value grown, shrunk, set NULL, empty,
  inline and grown again by writes and by updates, with the rounds
  each takes, and a write of a row not there, with the probe and
  without; deletes by records with and without blob fields; an update
  and a delete of a missing row, aborting and ignoring errors; two
  queries on each of two rows in one transaction; two threads racing
  deletes and inserts against writes that probe; and, with
  `IC_TEST_NDB_MGM`, a data node restarted during large writes. Each counts the parts by a scan of the parts table against
  the lengths MySQL reads.

### 12.5 Locked and committed reads, the lock reference, the unlock (1 week)

Exit: values written by MySQL read back the same; readers and writers
of the same rows, with values that check themselves, give no torn value
and no 266; a committed read of an inline value takes one round, and
one with `blob_lock_first` two, seen in a capture.

Done 2026-11-12, every test passing; the rounds were seen in a
capture on 2026-11-13 (chapter 05 §6.10, "Our client's rounds, seen"):
a committed read of an inline value in one round, one with the lock
first, and a locked one, in two, the second the commit alone:

- **The reads** of chapter 06's table: a locked read's row with its
  lock, then its parts; a committed read's row committed, all for an
  inline value, else read again shared with its lock reference (bit 20,
  pseudo column 0xFFEE after the columns), then the parts and the
  unlock; `set_blob_lock_first` taking the lock first, two rounds. A
  simple read goes as one that locks first (ours to choose: its lock is
  to be let go of once read, which only the unlock does for a value
  read in two rounds). A read of only columns without parts is the
  program's own, in one round.
- **The row read** is unpacked into the query's row and values: a blob
  field's head and inline bytes, the value sized to its length, each
  part's bytes put at its offset as its read comes, straight from the
  reply.
- **Parts are read** with simple reads asking for the data column by
  bitmask, ignoring errors (ours to choose: a part not there fails the
  query with 4267, as chapter 06 says, rather than rolling the
  transaction back with 626).
- **The unlock**, operation 7 with the distribution key flag, the lock
  reference's first word as its distribution key word and its other two
  as its key, goes alone, once the last of the parts is back, and is
  not waited for; none once a commit is asked for, which lets the lock
  go. Until the review of 1.1.0 (12.10) it went last in the first
  round of parts.
- **A committed read reads committed first only alone** (the author,
  the same day): its first round is planned when its transaction is
  sent, and read committed only if it is the transaction's only
  operation; otherwise it takes the lock first, as `blob_lock_first`
  does. Alone, it holds the transaction's commit back from its first
  round. An inline value is then done, and the commit ends the
  transaction at the client, as the coordinator holds nothing of it; a
  value with parts is read again with the locking reads, which begin a
  new transaction at the data nodes under the same transaction object
  (the author), the commit riding on the parts' round. A first version
  let the commit ride on the first round and read the parts in a
  transaction of the driver's own; holding the commit made that
  needless.
- **A commit alone waits for every operation sent** to have its
  reply: the coordinator aborts a transaction asked to commit while an
  operation still executes, with 253 (the author, the same day; chapter
  05 §6.7). Found when an unlock, not waited for, was still out as its
  transaction's commit went; a plain query's commit asked while it was
  out had the same fault. A commit riding on a batch's last request is
  not held.
- **A transaction begins at the coordinator** only with an operation
  other than a committed read, which leaves it nothing once run
  (chapter 05 §6.10): until one has gone, a commit or a rollback ends
  the transaction at the client, and each batch's first request carries
  the start flag. Found when a committed read sent alone and committed
  after came back rolled back; a plain committed read followed by its
  commit had the same fault.
- **The row read again, locked, is never a read's last round**: its
  parts are planned from the lengths that read brings, in the round
  after. Found when a committed read with parts, its commit asked
  first, failed with 7151: its parts had been planned beside the locked
  read from the committed read's lengths, that round counted as the
  last and carried the commit, and the parts' round then found the
  transaction committed. Beside a writer, a part the committed read's
  length named could also be gone by then, failing the read with 4267.
- Tests: unit tests of the reads' rounds, the part's row parsed, the
  heads and inline bytes unpacked into the values and the parts put
  after them, and the unlock's nine words; integration tests in the
  `blob` group: values MySQL wrote at every boundary, TEXT and
  LONGBLOB, 1 MiB too, read back the same by each read, the commit
  asked first and after, with the rounds each takes, and a row not
  there; parts on disk read without their padding; and readers and
  writers of the same rows, each its own way, meeting no torn value and
  no failure. The capture of a committed read's one round, and a
  locking one's two, was taken on 2026-11-13 with
  `tools/blob_rounds_capture.sh`, which `ic_trans --bytes` and
  `ic_read --lock-first` and `--locked` make possible.

### 12.6 The executor and the synchronous helpers (3 days)

Exit: the cases of 12.3 to 12.5 through an executor and through the
helpers; a request of many BLOB operations on many rows.

Done 2026-11-12, every test passing:

- **An executor's operations hold blob values.** `OpShape::new` takes
  an attribute record naming blob fields; each `KeyOp` of it holds a
  `BlobValues` with the query's calls, and its committed read's and
  write's flags. `define_op` swaps the holder into the pooled query
  (`ApidQuery::swap_blob_values`, checked to fit the record) and sets
  the flags; `complete_op`, a define that fails and an abandoned
  request swap it back, so nothing is copied. A shape naming blob
  fields refuses a program and reads after one
  (`IC_ERROR_NOT_SUPPORTED`), as a BLOB query runs none. A delete from
  a table with blob columns goes through, where it kept 7153.
- **Nothing new drives the rounds**: the executor's poll is the
  connection's, which sends each round after the first, and the commit
  asked for at admission waits inside the connection. A request counts
  once towards `in_flight`; `ExecutorStats::blob_rounds` gives the
  connection's count of rounds after a query's first, taken just after
  the poll, so that a request handed back has its rounds counted.
- **The helpers** `key_op::read_committed_blobs` and
  `key_op::write_key_blobs` run a query of the two records as a
  transaction of its own, by primary key, at a node holding the row,
  the caller's `BlobValues` lent to it and given back; the write takes
  a `WriteKind` (ours to choose: typed, as the transaction API's
  writes are, where `write_key` takes the operation's number) and its
  holder mutably, so that it is lent, not copied. `key_op::write_key`
  deletes from a table with blob columns the same way, in two rounds.
  `read_unique_committed` runs on the same path
  (`transaction_of_one`), unchanged. A helper's wait goes on past the
  reply timeout as long as rounds go, so that a value of many rounds is
  waited for to its end.
- C: the texts of `ic_apid_conn_write` and of 7153 changed with the
  helper's deletes; the C calls for values come with 12.8.
- Tests: integration tests in the `blob` group: a row's values by each
  kind of write through the helpers, read back by the helper and by
  MySQL, an insert of a row there, an update and a read of one not
  there, deletes by both helpers; through an executor, one request of
  twenty inserts, one of reads of every kind, a committed read alone
  with its rounds, a request rolled back by a duplicate, one of
  updates and writes, and one of deletes, half through a shape naming
  no blob field, the parts counted against MySQL's lengths after each.
  The guard test's helper delete now goes through, and the binding
  test's shape naming a blob field is made. Unit tests: values lent to
  a query come back uncopied, and an operation holds its shape's.

### 12.7 Unique keys (3 days)

Exit: reads, updates and deletes through a unique index of a table with
blob columns, checked as by primary key.

Done 2026-11-12, every test passing:

- **A unique query takes blob fields**: `ApidQuery::new_unique` holds
  their values, and so an executor's `OpShape::new_unique` and its
  operations do; the key record still names none.
  `key_op::read_unique_committed` refuses them, as it has no holder for
  them. In C a unique query and a unique shape refuse them until 12.8,
  as the others do.
- **The first round goes through the index** (item 7), as a
  `UNIQUE_OP_REQ` of the run's own: a read reads the row with its lock,
  an update or a delete the heads, exclusive, with its abort option;
  each asks for the primary key's columns after them, each by its
  header, as a MySQL server asks for blob columns after the bitmap
  (chapter 05 §6.10, seen). From the reply the run takes the primary
  key's words and their copy in the parts tables' first columns
  (`take_primary_key`), and goes by that key from the second round on:
  a read's parts; an update's or a delete's main row, which waits for
  the heads as a delete's does by primary key, with its parts. So a
  read takes the rounds it takes by primary key, an update two where
  by primary key its main row goes in the first, and a delete two. A
  query whose values have no parts goes through the index alone, in
  one round, asking for no key.
- **A read through an index always locks** (chapter 05 §6.8): a
  committed or simple read takes the shared lock, the committed one
  with bit 20 as before, and holds it to the commit; it reads no lock
  reference and sends no unlock.
- **Ordering**: a unique query keeps its order with every BLOB query of
  its transaction on the same table (ours to choose: its row's primary
  key is not known before its first round is back, and a table with
  blob columns seldom needs to be fast through a unique index).
- **Refusals** through an index are shared with every operation through
  one (`through_index_allows`): an insert or a write, and an update
  whose values hold an indexed column (7155). A delete through a unique
  index no longer keeps 7153; a takeover and an unusable blob column
  still do.
- Tests: the heads' parse gives the words it took; integration tests in
  the `blob` group: each kind of read through the index of rows
  written by primary key, the values, the row and the rounds as by
  primary key; updates through the index growing, shrinking and
  setting NULL, the parts counted against MySQL's lengths; an update
  of a row not there (626); an executor's unique shape reading every
  row in one request and deleting three; deletes on a connection by a
  record naming no blob field; and a key of an INT and a VARCHAR found
  through the index, MySQL's values read, updated and read back by
  MySQL, and every part deleted with its row. The guard test's delete
  through a unique index now goes through, the parts with the row.

### 12.8 C ABI, chapter 04, the user guide, examples in Rust and C (3 days)

Exit: the C API test reads and writes blob values; the examples build
and run.

Done 2026-11-13, every test passing:

- **C calls** for values, every one an addition: on a query
  `ic_apid_query_blob`, `_set_blob`, `_set_blob_null`, `_blob_buffer`,
  `_set_blob_lock_first` and `_set_blob_probe`; on a request's
  operation `ic_request_blob` and the same setters; a holder,
  `IC_BLOB_VALUES` (`ic_blob_values_create`, `_free`, `_get`, `_set`,
  `_set_null`, `_buffer`, `_clear`); and the helpers
  `ic_apid_conn_read_committed_blobs` and `ic_apid_conn_write_blobs`.
  Ours to choose: C names a blob field by its id, as every C record
  call does, where Rust names it by its position
  (`BlobValues::position_of` maps one to the other); a value comes back
  as a pointer and a length, NULL for NULL and never NULL for an empty
  value; a buffer is made the length asked for, its old bytes kept as
  far as they reach, for C to fill; and the write helper is named after
  `ic_apid_conn_write`, the C form of `write_key`, not
  `_write_key_blobs` as planned above, since `ic_apid_conn_write_key`
  defines a query on a transaction.
- `IC_GLOBAL_OPTIONS` gained `blob_round_bytes` and `IC_EXECUTOR_STATS`
  `blob_rounds`, read and written field by field; 4266 and 4267 are
  named (`IC_NDB_ERROR_BLOB_TOO_LONG`, `_BLOB_DAMAGED`). The guards
  that kept C queries and shapes from blob fields are gone.
- **Docs**: the header's preamble (handles, blob values, sizes);
  chapter 04's blob section with the C calls and an example in both
  languages; the user guide's new section 8, "Blob columns", in both
  languages, the sections after it renumbered; the examples' README.
- **The `blobs` example**, in Rust and C, on `ic_ex.t4` (added to
  `setup.sql`): a TEXT and a LONGBLOB written and read back with a
  holder, updated by primary key with the TEXT set NULL and the
  LONGBLOB filled in place, read through the unique index, then read
  and deleted through an executor, every result checked.
- Tests: `BlobValues::position_of` and the C names of 4266 and 4267 in
  unit tests; in the C API test, values on a connection, set and filled
  in place, read committed and locking first, through the unique index
  read and updated to empty and NULL, through an executor written and
  read, and with a holder written, read and deleted, at 16 KiB a round
  so that each takes several.

### 12.9 Measured (2 days)

`ic_bench` with a TEXT column of 200 B, 4 KB and 100 KB; chapter 12
updated.

Done 2026-11-13, every test passing:

- **`ic_bench`** takes tables with blob columns: its attribute record
  names every column, its key record every column but those, which a
  key record may not name (it had used one record for both, and
  measured nothing until they were two); and a TEXT or BLOB column
  gets `--bytes` bytes as a VARCHAR does, filled in place in the
  value's buffer, so that the tool allocates nothing per operation.
  `--lock-first` has committed reads take their lock in the first
  round. The report adds the blob bytes an operation wrote or read
  and the rounds it took after its first, from `conn.blob_rounds()`,
  or from `ExecutorStats::blob_rounds` through executors, and names
  the last signal nothing waited for.
- **`tools/blob_bench.sh`** runs the measurement into one log, a table
  for each value: a VARCHAR of 200 bytes as the baseline; a TEXT of
  200 bytes, all inline; a TEXT of 4 000, two parts; and 100 000
  bytes; each read committed first, read with the lock first, and
  updated, on one user thread and on eight, the 100 000 bytes also
  with two receive threads; the baseline and the 4 000 bytes also
  through executors, one for 64, 256 and 1 024 application threads
  and two for 1 024; then the allocations per operation at 4 000.
  Every table is written and read before any is updated, and the
  updates go 30 seconds apart: on MTR's default redo log, four files
  of 64 MB, a first run on the development cluster had 4 000-byte
  updates fail with 410 within seconds, and the next table's rows
  refused. The author gave the fixed-ports cluster files of 1 GB
  (2026-11-13). Ours to choose: 100 000 bytes go in a
  MEDIUMTEXT, the smallest type that holds them, since writes are held
  to the MySQL type's limit and a TEXT holds 65 535; in batches of 10,
  not 200, so that a batch is about 1 MB; and 1 000 keys a thread, 50
  at 100 000 bytes, more than a thread has in flight, so that no
  thread has two updates of one row out at once.

Measured 2026-11-13 against the release cluster, on user threads and
through executors with 64 to 1 024 callers; chapter 12's "Blob
columns" is written from it. Found on the way:

- **Signals nothing waited for**: 176 in the 4 000-byte updates on
  eight threads, 2 in the inline ones, none on one thread, and no
  operation failed; a second run had 365 and 518, the last of each
  signal 20 from node 2, which neither chapter 05, our table of
  signals nor the dissector names. Signal 20 is the data node's
  heartbeat for a scan still running, which keeps the API from ending
  it at its 6-minute reply timeout (the author, 2026-11-13). We route
  no signal 20, so each counts as a stray and none resets a reply
  clock: a scan running longer than `reply_wait_ms` without a batch
  would end with 4012 while its data node reports it running. Its
  words are our pointer and the transaction id, and the only thing to
  do is set the timers; nothing is answered (the author). Now taken
  as `PROGRESS_REP` (chapter 05 §6.7): routed to the transaction or
  scan it names, whose wait for replies starts again, and dropped
  uncounted when it names nothing live; `ic_bench` also prints the
  first words of the last stray. Its first run still had 988 strays:
  the signal came one word long, our pointer alone, a RonDB bug the
  author is mending to send three words. Every `PROGRESS_REP` is now
  taken, never unexpected: with the id it is checked, without it our
  pointer alone names the record (the author, 2026-11-13). The next
  run of the inline updates on eight threads had none, and neither had
  a whole run of the script at 14:09, every round as expected and no
  operation failing; its rates are not used, the machine running MTR
  tests beside it and data node 2 just restarted.
- To look at after this step, from chapter 12: what makes an inline
  read cost 600 ns more on eight threads and 105 on one; the inline
  update's commit alone, which keeps it from scaling; the blob path's
  1.6 to 1.7 times its key operations' cost; blob updates through an
  executor, whose loop at 256 callers makes a pass and nearly a write
  for each request; and the four allocations an operation.

The tests are the integration group `blob`, beside unit tests of the
head, the arithmetic, the planner and the commit held.

### 12.10 The review of 1.1.0 (2026-11-13, done 2026-11-14)

A review of everything between 1.0.0 and 1.1.0, each finding checked
against the code. Fifteen held, and all are fixed on `trunk`
(2026-11-14), in three steps: the first four, the next seven, and the
last four, which change what the client spends and nothing it does;
1.1.0 itself takes no changes. They are released in 1.1.1.

1. **The unlock went with the first round of parts**, not after the
   last: in a transaction left open, a value with more part data than
   `blob_round_bytes` had its later parts read with the main row let
   go, and a writer between them could give a torn value or a false
   4267. Beside the parts of its own round it was no safer, since
   operations on different rows of one batch run in no set order (item
   1). It now goes alone, once the last of the parts is back, and a
   read that failed lets its lock go the same way. A read in a
   transaction left open sends one request more; one that commits is
   as it was.
2. **A write that failed after its main row went in could commit.** A
   write or an update whose old head the client could not read failed
   its query, but its main row's write, sent beside the head read, had
   gone in, nothing rolled the transaction back, and the commit it held
   was let go: the row then had the new head and none of its parts.
   Such a query now rolls its transaction back before it completes. An
   operation that fails with its row untouched, as an update of a row
   not there that ignores errors, leaves the transaction open as
   before.
3. **A query with no blob value could overtake a BLOB query on its
   row.** A delete from a table with blob columns sends its main row's
   delete in its second round, and only BLOB queries waited for it: a
   write of the same row defined after it went with its first round,
   and the delete then took the row. A BLOB query waiting for another
   was overtaken the same way. Such a query now waits its turn ("The
   driver").
4. **A query through a unique index waited for one query, not all.**
   It waited for the latest BLOB query still running on its table. Two
   by primary key on different rows run side by side, so one of them
   could still be writing the row the index led to. It now waits for
   each.

Tests: integration tests in the `blob` group for the first, the third
and the fourth, each failing on 1.1.0: a row locked until a read's last
part is back, with the unlock's round counted; a row deleted and
written again, and one inserted and updated twice, in one transaction;
and an update through a unique index behind two by primary key. The
second needs a stored head the client cannot read, which nothing here
can write: a unit test of the run's decision stands in for it.

5. **A BLOB read that succeeded reported a result length of 0**,
   which the header gives as a row that was not there: the query's
   completion set it to 0 whatever the read brought. It is now the
   bytes of the main row, each value's first bytes among them and not
   its parts', and 0 only for a read that failed.
6. **A completed read could not be freed while its unlock was out**:
   `free_query` was refused with `IC_ERROR_TRANSACTION_ACTIVE`, though
   the query does not wait for the unlock, and the callers that drop
   the result kept the query for good. With the unlock in a round of
   its own (the first fix) every such read in a transaction left open
   would have met it. The query is now freed, and the unlock's
   operation when its answer comes, finding its query gone.
7. **A read sized its buffer to the stored length** before a part of
   it had come: a head with a wild length made the read ask for that
   much memory, and stop the program when there was none. The buffer
   now holds the inline bytes, is given room for the length up to
   1 MiB, and grows as the parts come, so that such a head costs what
   its first round brings and then fails with 4267. A length whose
   parts would be numbered past 32 bits is 4267 at once.
8. **A synchronous helper gave up on a transaction that was alive.**
   `wait_for_end` counted the reply timeout and a second from its own
   start, while the transaction's wait starts again with each send
   and with `PROGRESS_REP`: a helper returned `IC_ERROR_TIMEOUT`, and
   the AUTO_INCREMENT one gave its connection up, for a transaction
   its coordinator had just said was running. It now waits by the
   transaction's own clock. The helpers' loop through BLOB rounds,
   which did the same for sends only, is gone.
9. **The C functions that size a blob buffer took any length**, two of
   them, `ic_blob_values_buffer` and `ic_request_blob_buffer`, outside
   the panic guard: a length no memory holds stopped the program. A
   length past what a write takes is now refused with 4266 before any
   room is made, and one there is no room for with
   `IC_ERROR_MEM_ALLOC` (7005, a define the header gains), the field
   as it was; all three are guarded. In Rust `blob_buf_sized` does it,
   on a query, an operation and a holder; `blob_buf_mut` still hands
   out the buffer itself. This changes one thing for a C program built
   against 1.1.0: a buffer longer than the column's type holds is
   refused when it is asked for, where it was refused when the query
   was defined.
10. **Three texts described 1.0**: the header's on
    `IC_ERROR_DELETE_WITH_BLOBS`, `write_key`'s, and 4266's, which
    spoke of columns without parts only. The user guide's table of
    codes said the same of 7153.
11. **`ic_bench`, `ic_trans` and `ic_read` refused a table with a blob
    column that cannot be used**, since they named every column and no
    record may name such a one; 1.0's read them, without their blobs.
    They now leave such a column out, saying which and why, and take a
    NOT NULL one for a column no row can be made without.
    `TableDef::usable_field_ids` gives the fields a record may name.

Tests for these: the blob reads of the integration tests check the
result length, on a connection and through an executor; a read freed
with its unlock out, and nothing of it left once the transaction has
ended (`queries_open`, new); unit tests of the buffer that grows, of
the longest value a column keeps, of the sized buffer and of the
transaction's clock; the C tests ask each of the three functions for a
buffer no column holds. The seventh has no test against a cluster, for
want of a way to write such a head, and the eighth none of a helper
outliving its first wait, which needs a coordinator that says it runs.

12. **A transaction's bookkeeping of its BLOB queries was quadratic
    in their number.** Each one starting looked at every one running
    for whom to wait for, each one ending at every one for who waited
    for it, with a copy of the list, and every send at every one for a
    committed read to decide: a thousand in one transaction took about
    a million looks. The transaction now keeps them by table
    and by row (`RunBook`): a query finds the latest on its row by a
    word made of its key words, each one knows who waits for it, and
    the committed reads that wait for the send are a list of their
    own. A query whose row is not known by its key becomes its table's
    barrier: it waits for the latest on each row and takes those rows
    over, and every later one waits for it, so that a run of such
    queries waits for one each where each waited for all before it.
    Two rows whose key words give one word are taken for one row, and
    the later waits. The rows are a list in the order they came, and a
    hash map says only where in the list each is: a hash map's own
    order changes from one run of the program to the next, so it is
    never walked (chapter 07), and the barrier waits for its rows in
    the same order every time. What a transaction kept is used by the
    next, so that a transaction of one BLOB query allocates nothing
    for it.
13. **Each operation of a run built and copied a record it never
    used**, of its table's every column: once for each part operation
    and each main row operation a query made. They now have a record
    of no fields.
14. **`walk_packed` was a second parser of the packed row**, beside
    the one that unpacks a row by a record. `PackedRow` in `row_codec`
    is now the one parser of that layout, the mask and where each
    value starts; the two differ only in what they do with a value.
15. **Every send looked each query up five times**, and its
    transaction once for each: whether it was packed, twice, whether
    it was a committed read, and twice to send it. A query is now
    looked up once as it goes, the last request of the batch is found
    from its end, and the transaction is looked up once for the batch.
    A branch for a query that could not be sent, which nothing could
    reach, is gone.

Tests for these: unit tests of `RunBook`, for rows, barriers, a row
left and what is kept for the next transaction; the rest is covered by
what already tested it, the packed row by its unit tests and its fuzz
target, the order of queries on a row by the three integration tests
of the first step, and the send by every test that sends. No rate was
measured again: the first three change BLOB queries only, and the last
saves looks, not requests.

One thing seen and left: `leave_transaction` walks its transaction's
whole list of sent queries for each one that completes, in every
transaction and since 1.0, so that a batch of 500 costs some 125 000
compares. It is not of this review's range, and was done after it
(12.11).

### 12.11 A query leaves its transaction in one step (2026-11-16)

What the review saw and left (12.10). Each query that completed was
looked for through its transaction's whole list of queries sent, taken
out by moving every later one up a place, and then looked for through
the list of those defined: for a batch of 500 some 125 000 compares
and as many moves, in every transaction and since 1.0. A callback that
defines the next query as each one completes, the usual way to keep a
connection busy, made the second list grow as the batch came in, and
the walk of it with it.

The list of queries sent is now a `SentList` (`transaction.rs`). Each
query sent gets the next number and the place it names, and keeps the
number (`Execution::sent_no`): it leaves by it, with no search. A
place left stays, empty, until those before it are empty too, when the
list's start moves past them, so that a place is passed once as it is
taken and once as it goes. The order on the list is still the order of
sending, in which a rollback, a failed coordinator and the reply
timeout fail the queries still out. A query that a send has taken is
on that list and not among the defined, so those are searched only for
one that failed before it went. A list's room still goes from one
transaction to the next.

The list reaches from the oldest query still out to the last one sent:
a query out for long while others come and go keeps their places,
eight bytes each, until it is back. What walks the list passes the
empty places too. `ops_out` does so for each completion while a commit
asked for alone waits and a BLOB query is at the list's start; that
case is left as it is.

Tests: unit tests of `SentList`, for a query leaving from the middle,
the start and the end, numbers that name no one, numbering on past the
last number, and the room kept; every integration test completes its
queries through it. No rate was measured.

### Not in this phase

Scans of blob columns, and takeovers (the next step after this phase);
reading or writing part of a value, and streaming; appending; events;
stripes above 0; tables partitioned by the user; TTL and ring-buffer
tables; parts placed beside their row on a fanout table; the first
blob layout.

## Later — after the first version

Not needed in a first version (the author, 2026-10-20): TLS to the data
nodes and the management server; choosing nodes by location domain;
BLOB, TEXT and JSON through the parts table, and with them deletes on
such tables (moved to phase 12 by the author, 2026-11-11; what it
leaves out stays here); the three collations that weigh a character by its
neighbours (latin2_czech_cs, cp1250_czech_cs, tis620_thai_ci), whose
keys are placed in turn and whose ordered runs are refused (utf8mb4's
are hashed and merged since phase 8, §8.6); the C++ header and bindings
for other languages; events; DDL (a client creating a table with an
AUTO_INCREMENT column writes its counter row); the full interpreter;
pushdown joins; aggregation pushdown; ring buffer tables; TTL options;
rate-limit and user-id flags; the deferred unique check. Any of them
may move into phase 11 if an early application needs it.

Weighed in phase 11 and kept for later (the author, 2026-10-22): a
Rust stream over the scan reader, with the Rust futures over executors
(chapter 04, "Kept for later").

**Release 1.0.0** (the author, 2026-11-05) is cut after phase 11, on a
branch of its own, `1.0.0`, which takes the fixes to the release;
`trunk` (until then `RUST-iclaustron`) is the development branch, and
every change goes to both. Since 2026-11-12 (the author) a released
branch takes no further changes: everything goes to `trunk`. 0.2 and
0.3 were never tagged: what they were to hold is in 1.0. How a release
is made: `doc/releasing.md`.
Before the tag `legacy-c/` was removed from both branches, as chapter
09 foresaw; the C code is on branch `main` (`doc/rust/README.md`, "Reference
trees").

**Release 1.1.0** (the author, 2026-11-13) is cut after phase 12, on
its branch `1.1.0` made from `trunk`: blob columns by key, nothing
removed or changed from 1.0.0.

**Release 1.1.1** (the author, 2026-11-16) is cut on its branch
`1.1.1` made from `trunk`: the fifteen fixes of the review of 1.1.0
(12.10) and a query leaving its transaction in one step (12.11).

**Data nodes of RonDB 26.02** (looked at 2026-11-05). Release 1.0
needs data nodes of 26.10.0 or later; the author asked whether the bar
could be 26.02.9. Three things it uses are missing from 26.02.9, and
the first two from every 26.02 so far (26.02.13 in development):
- The collation request (signals 984–986, chapter 05 §8.2). 26.02's
  highest signal number is 951, and a data node stops on a signal
  numbered past its highest. The request goes out the first time a
  table with a character column is bound, so nearly any table would
  stop a node.
- Integer columns read into registers by their types (RonDB
  bab40b92982, chapter 05 §9.2). 26.02 fills a column of 32 bits or
  fewer out with zeros, so a negative value compares through a register
  as a large positive one, and a BIGINT UNSIGNED above 2^63 as a
  negative one: wrong answers, no error. Only a comparison with an
  integer, an input or a sum goes through registers; column tests and
  assignments are right.
- A scan that names no owning record, as every committed read of ours
  does (chapter 05 §7.2, word 8): 26.02.9's coordinator requires a
  valid owner and stops the node. Mended by d9f777a6847, in 26.02 as
  5f1e93882a3, first released in 26.02.12.

Everything else 1.0 relies on is in 26.02.9 already: release ids,
which a coordinator without them reads past; the dropped-table notice
(26.02.5); fanout tables; the instructions 71, 72 and 121; every
configuration parameter we read; the socket handshake; the dictionary's
keys; and our announced 26.10.0, which a data node accepts from any API
node of its own version or newer. Smaller in 26.02 but not a dependency:
a row of at most 7 500 words, against 18 000 (chapter 05 §13), so the
`big_rows` group cannot run there. The author is to bring the first two
to 26.02 later; the bar is then the first 26.02 release that has them,
and chapter 01's "no version gating" is to be weighed again.

## Working method per module (all phases)

1. Read the C header and source; copy the header prose into Rust doc
   comments (it is our text). Check every protocol constant against 26.10.
   Each protocol fact goes into chapter 05 in our words before the code
   that uses it; code comments cite the chapter 05 section.
2. Write the Rust module with the same file name and function names as
   the C, and give anything the C does not have a name of our own that
   says what it does, never a RonDB name (chapter 09).
3. Port or write unit tests; for protocol code add a golden vector from a
   capture.
4. Write the crate `MODULE.md`: source files, deviations, glib
   replacements, open items, and a "Rust notes for C readers" section
   explaining any construct not covered by chapter 11.
5. `cargo fmt`, `cargo clippy`, `cargo xtask style`; review against
   [07-style-guide.md](07-style-guide.md).

## Risks and mitigations

| Risk | Mitigation |
|---|---|
| iClaustron's protocol knowledge is NDB 7.2.9; anything not re-verified against 26.10 is suspect | every protocol constant is backed by a chapter 05 section, checked against 26.10; Phase 3 signal tracing shows mismatches immediately |
| Legacy vs TLS-capable socket auth (Q2) | settled: only the TLS-capable line is sent, and every 26.10 cluster accepts it (chapter 10) |
| The rename (6.1) changes something on the wire | a pure rename: a capture taken before replays byte for byte after; every test passes unchanged |
| A RonDB name creeps back in | `cargo xtask names` reads the names from a RonDB tree at check time; review checklist item |
| character-set weights wrong | the end-to-end check against the partitions the data nodes report (8.6); a wrong weight costs a hop, never a wrong answer, until the ordered merge of phase 8, whose exit compares with MySQL's `ORDER BY` |
| A fragment train the coordinator drops gets no reply | the 4012 timer of 6.3 comes before the fragmenting sender of 6.6 |
| Scan flow control starves an executor | credit per receiver, rows copied out of receive pages (8.3, 8.4); measured with many consumers |
| Interpreter encoding is large | phase 9 starts by writing chapter 05 §9; basic first; register-only programs, spill strategy decided later |
| Performance below target with dedicated receive threads | benchmark at Phase 5 and 7; tune receive thread count, batching, page sizes; the model itself is fixed |
| Clean-room slips | review checklist item; `MODULE.md` cites, never quotes; RonDB is named only in chapter 05, never by file and line |
| Scope creep into RonDB-only features | Later, by decision (replanned 2026-10-20) |

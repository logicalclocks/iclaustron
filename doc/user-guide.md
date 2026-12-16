# iClaustron user guide

iClaustron is a Data API for RonDB: a library an application links to
read and write rows of a RonDB cluster directly, as an API node: by
primary key and by unique key, in transactions, and by scans of tables
and of ordered indexes, with conditions and updates that run on the
data nodes. It is written in Rust and has a C API; this guide covers
both, against RonDB 26.10, as of release 1.1: the key operations of
0.1, executors and scans (section 5), programs (section 6),
AUTO_INCREMENT and tables without a primary key (section 7), and, new
in 1.1, blob columns (section 8). What changed from release to release
is in [`CHANGELOG.md`](../CHANGELOG.md).

The examples in `examples/` are the same twelve programs in Rust and in
C, and the guide quotes them. The C API's reference is its header,
`include/iclaustron/ic_apid.h`; the Rust API's is `cargo doc`; the
design behind both is `doc/rust/04-api-design.md`.

## 1. What you need

- **A RonDB 26.10 cluster** with a free API slot for each program that
  connects: an `[api]` section in the cluster's configuration that
  names no node id, or one that names the id the program asks for.
- **Network access** from the program to a management server (port
  1186 by default) and to every data node's port, which the management
  server tells the library at run time.
- **To build**: Rust (the toolchain in `rust-toolchain.toml`) for the
  library itself; a C compiler for the C API.

The tables are made through a MySQL server of the cluster, as usual;
iClaustron reads and writes their rows. `doc/dev-cluster.md` sets up a
development cluster on one machine.

### Building and linking

From Rust, depend on the crates by path or git, at a release's tag:

```toml
[dependencies]
ic_apid = { git = "https://github.com/logicalclocks/iclaustron", tag = "v1.1.1" }
ic_port = { git = "https://github.com/logicalclocks/iclaustron", tag = "v1.1.1" }
```

Each release has a branch of its own (`1.1.1`), which takes no further
changes once released; development goes on in `trunk`, and fixes reach
programs in the next release.

and name each item from its module, as the examples do:

```rust
use ic_apid::apid_global::ApidGlobal;
use ic_apid::apid_global::GlobalOptions;
use ic_port::IcError;
```

From C, install the library, `libiclaustron`, with its header and a
pkg-config file, then build with pkg-config:

```sh
cargo xtask install /usr/local        # or any prefix
cc -o prog prog.c $(pkg-config --cflags --libs iclaustron)
```

```c
#include <iclaustron/ic_apid.h>
```

A program records the library's major version, `libiclaustron.so.1` on
Linux and `libiclaustron.1.dylib` on macOS, and runs with any 1.x. One
built against 0.1, whose ids were 32 bits, is to be built again.
`ic_api_version` gives the version at run time, `IC_API_VERSION_MAJOR`
and its two neighbours the one a program was compiled with.

## 2. Connecting

One call starts the library: it asks a management server for a node id
and the cluster's configuration, starts the threads that keep the API
node in the cluster, and returns. The data nodes are connected in the
background; wait for them before the first transaction.

```rust
let global = ApidGlobal::connect("localhost:1186", Some("my_app"),
                                 &GlobalOptions::default())?;
if global.wait_for_all_started(30_000) == 0 {
  // no data node is up
}
let mut conn = global.create_connection()?;
```

```c
IC_GLOBAL_OPTIONS options;
IC_APID_GLOBAL *global;
IC_APID_CONNECTION *conn;
uint32_t started;
int32_t ret;            /* 0, or the error code, from every call */

ic_global_options_init(&options, sizeof options);
ret = ic_apid_global_connect("localhost:1186", "my_app", &options, &global);
ret = ic_apid_global_wait_for_started(global, 30000, 1, &started);
ret = ic_apid_global_create_connection(global, &conn);
```

**The connectstring** is a list of management servers, `host[:port]`
separated by commas, tried in turn; `nodeid=N` among them asks for that
node id rather than one the management server chooses, and
`bind-address=host` binds every socket to that local address first.
For example `mgm1:1186,mgm2:1186,nodeid=70`. The name the program gives
is what the management server shows for its node.

**Options**, fixed for the life of the global:

| Option | Default | Meaning |
|---|---|---|
| `receive_threads` | 1 | threads reading the data nodes' links; more when many threads send much |
| `reply_wait_ms` | 0: six minutes | how long a transaction waits for its replies before it ends with 4012; less to give up sooner, never more than six minutes, after which a data node will never answer |
| `mgm_timeout_ms` | 30 000 | how long a management server has to answer |
| `auto_increment_prefetch` | 4 096 | AUTO_INCREMENT values a refill reserves for a table (section 7) |
| `auto_increment_step`, `auto_increment_offset` | 1, 1 | as MySQL's `auto_increment_increment` and `auto_increment_offset` (section 7) |

**One global per cluster.** A program that talks to several clusters
starts a global for each. Stopping the global (dropping it, or
`ic_apid_global_free`) stops its threads; free its connections first.

**One connection per thread.** A connection is one thread's view of the
cluster: its queries, its transactions, its replies. A thread makes its
own with `create_connection`; it may be handed to another thread, but
only one uses it at a time. A process has at most 4 711 connections at
once, as many as RonDB lets an API node have
(`IC_ERROR_TOO_MANY_USER_THREADS`, 7139).

## 3. Tables, indexes and records

**Binding.** `table_bind(db, table)` fetches a table's description from
the cluster, once for every connection of the global; `index_bind(db,
index, table)` a unique index's. A MySQL server names the hash index of
`UNIQUE KEY k` `k$unique`. When a data node says a table or index has
changed or gone since it was bound (the schema errors 241, 283, 284,
709, 710 and 723), the library lets the description go, and the next
bind fetches it again: bind again and retry.

**A record** says how a row is laid out in the program's memory: for
each field, where its value is and where its null bit is. The values
are kept as the data nodes keep them, so nothing is converted on the
way in or out. In Rust a row is a slice of bytes, and the record says
where each field lies in it; here the layout of the C struct below,
field by field:

```rust
// id at 0; val at 4, null bit 0; code at 8; name at 12, its length
// byte and then 32 bytes, null bit 1; the null bits in byte 45
let spec = [
  FieldSpec::not_null(id_of_id, 0),
  FieldSpec::nullable(id_of_val, 4, 45, 0),
  FieldSpec::not_null(id_of_code, 8),
  FieldSpec::nullable(id_of_name, 12, 45, 1),
];
let rec = Record::new(&table, &spec, 48)?;
```

In C a record is usually over a struct:

```c
struct t1_row {
  uint32_t id;        /* INT UNSIGNED NOT NULL, the primary key */
  int32_t  val;       /* INT, nullable: null bit 0 */
  uint32_t code;      /* INT UNSIGNED NOT NULL, the unique key */
  uint8_t  name_len;  /* VARCHAR(32) latin1, nullable: null bit 1 */
  char     name[32];
  uint8_t  null_bits;
};

IC_FIELD_SPEC spec[4] = {
  { id_of_id,   offsetof(struct t1_row, id),       IC_NO_NULL_BIT, 0 },
  { id_of_val,  offsetof(struct t1_row, val),
                offsetof(struct t1_row, null_bits), 0 },
  { id_of_code, offsetof(struct t1_row, code),     IC_NO_NULL_BIT, 0 },
  { id_of_name, offsetof(struct t1_row, name_len),
                offsetof(struct t1_row, null_bits), 1 },
};
ret = ic_record_create(table, spec, 4, sizeof(struct t1_row), &rec);
```

(the field ids from `table.field_id(name)`, `ic_table_def_field_id`
in C). A program that would
rather not write the struct asks the library to lay the row out,
`Record::default_for(&table, None)` or `ic_record_create_default(table,
NULL, 0, &rec)`, and finds each field with `ic_record_field` (offset
and size). The examples' `describe` prints both for a table.

How values are kept:

| Type | In the row |
|---|---|
| TINYINT, SMALLINT, MEDIUMINT, INT, BIGINT, signed or not | 1, 2, 3, 4, 8 bytes, little-endian |
| FLOAT, DOUBLE | 4, 8 bytes, IEEE, little-endian |
| CHAR(n), BINARY(n) | the field's bytes; CHAR padded with the character set's spaces, BINARY with zeros |
| VARCHAR, VARBINARY up to 255 bytes | one length byte, then the bytes |
| longer VARCHAR, VARBINARY | two length bytes, little-endian, then the bytes |
| DECIMAL | MySQL's packed binary decimal |
| DATE, TIME, DATETIME, TIMESTAMP, YEAR, and their fractional forms | as the data nodes keep them (`doc/rust/05-ndb-protocol.md` §8.1) |
| BIT(n) | n bits, in 32-bit words |

The field's size in the row is the longest value with its length bytes:
`VARCHAR(32)` in latin1 is 33 bytes, in utf8mb4 129. A null bit is set
for NULL; a field that is NOT NULL has none.

**Key records.** A query has two records: one for its key and one for
the values it reads or writes. The key record holds every primary key
field, or for a query through a unique index every indexed field. One
record covering every field serves as both.

**Blob columns** (BLOB, TEXT, JSON, GEOMETRY) are read and written
whole when a record names them; a default record leaves them out, so a
program that does not name one never pays for them. A blob field takes
no room in the row and has no null bit: its value is kept beside the
row (section 8).

**Tables without a primary key** have a last column of their own,
`$PK`, BIGINT UNSIGNED, which MySQL adds as the table's key and fills
from the table's AUTO_INCREMENT counter. iClaustron shows it as the
ordinary column it is: records hold it, key operations go by it, a
scan reads it. `table.hidden_key()` names it, and its `IC_FIELD_INFO`
says `hidden_key`, for tools that list columns and would leave it out.
An insert takes its value as section 7 says.

## 4. Queries and transactions

### Queries

A query is made once on a connection and used again and again:
`create_query(table, key_rec, attr_rec)`, or `create_unique_query(index,
key_rec, attr_rec)` through a unique index. **It owns its rows**,
sized by its records. For each use the program fills the key row (and
for a write the attribute row), defines the query on a transaction, and
once it has completed reads the attribute row. Between being defined
and completing, the rows are the library's.

```rust
let q = conn.create_query(&table, &rec, &rec)?;
conn.query_mut(q).expect("just made").key_row_mut().copy_from_slice(&key);
```

```c
IC_QUERY_ID q;
uint8_t *key;
size_t len;

ret = ic_apid_query_create(conn, table, rec, rec, &q);
key = ic_apid_query_key_row(conn, q, &len);   /* valid until freed */
memcpy(key, &row, sizeof row);
```

A query is idle, defined, sent or completed. Once completed it is idle
again when it is taken (below), and can be defined anew; `free_query`
lets it go. In C a query, a transaction and a scan are named by a
64-bit id (`IC_QUERY_ID`, `IC_TRANS_ID`, `IC_SCAN_ID`), and each batch
of a scan's by one of its own (`IC_SCAN_BATCH_ID`). An id is never 0,
and one whose query, transaction, scan or batch is gone, freed, closed
or handed back, is refused if used again, never followed: a later one
always has an id of its own.

**Reads** (`read_key`), by kind:

| Kind | Lock |
|---|---|
| `Simple` | a shared lock, let go of when the read is done |
| `Locked` | a shared lock, held until the transaction ends |
| `Exclusive` | an exclusive lock, held until the transaction ends |
| `Committed` | none: the last committed value |
| `ExclusiveNoWait` | as `Exclusive`, failing at once rather than waiting for another's lock |

Through a unique index the data nodes take a shared lock for a simple
or committed read too, held until the transaction ends.

**Writes** (`write_key`): `Insert` (the row must not be there), `Update`
(it must), `Write` (insert, or overwrite what is there), `Delete`.
Through a unique index there is no insert or write, and an update may
not set an indexed column: the row is found by it
(`IC_ERROR_INDEXED_COLUMN_UPDATE`, 7155). Every row size the table
allows can be written: a request too large for one message goes in
several.

**On error**: by default a failed write rolls its transaction back and
a failed read only fails itself; `AbortOnError` and `IgnoreError` say
otherwise (a committed read always ignores). **Batching hint**: `Safe`
or `Unsafe` tells the data node whether a write depends on those before
it in its batch.

### Transactions

A transaction is started on a connection, given queries, and asked to
commit or roll back:

```rust
let hint = conn.hint_for_key(&table, &rec, &key);
let t = conn.start_transaction(hint, Some(&table))?;
conn.write_key(q, t, &WriteKeyArgs { kind: WriteKind::Insert,
                                     ..WriteKeyArgs::default() })?;
conn.commit_transaction(t)?;
// send and poll until conn.transaction(t) is done, then
conn.close_transaction(t)?;
```

```c
IC_TRANSACTION_HINT hint;
IC_WRITE_KEY_ARGS args;
IC_TRANS_ID t;

hint = ic_apid_conn_hint_for_key(conn, table, rec, key, len);
ret = ic_apid_conn_start_transaction(conn, hint, table, &t);
ic_write_key_args_init(&args, sizeof args);
args.kind = IC_WRITE_KIND_INSERT;
ret = ic_apid_conn_write_key(conn, q, t, &args);
ret = ic_apid_conn_commit_transaction(conn, t);
while (!ic_apid_transaction_is_done(conn, t))  /* send and poll */
  ret = ic_apid_conn_flush(conn, 100, true, NULL);
ret = ic_apid_conn_close_transaction(conn, t);
```

**The hint** chooses the data node that coordinates the transaction.
`hint_for_key` hashes the key as the data nodes do, character columns
in their collation included, and chooses the node that holds the row,
so the transaction's first round trip stays on one node; for a
transaction that starts through a unique index, `hint_for_unique_key`,
with the index's own table (`start_transaction_on_index` in C). `Any`
takes the next started node in turn, `Node(id)` that node. A hint is
only a choice of node: a transaction may touch any row.

Starting is local: the data node hears of the transaction with its
first query. A commit or rollback goes with the next send, on the last
query not yet sent or alone. **A transaction is done** when it has
ended and every query in it has completed; it then says how it ended
(`Committed` or `RolledBack`), with what error, and for a commit the
global checkpoint it belongs to. `close_transaction` lets it go.

## 5. Three ways to work

### Synchronously

The synchronous calls do one query as a transaction of its own, send
it, and wait: `key_op::read_committed`, `read_unique_committed` and
`write_key` in Rust, `ic_apid_conn_read_committed`,
`ic_apid_conn_read_unique_committed` and `ic_apid_conn_write` in C. They
take the program's own rows, and suit a thread that does one thing at
a time; a connection per thread is the way to scale them.

```rust
let mut row = vec![0u8; rec.row_size() as usize];
let found = key_op::read_committed(&mut conn, &rec, &key, &rec, &mut row)?;
```

```c
struct t1_row key, row;
bool found;

ret = ic_apid_conn_read_committed(conn, rec, (const uint8_t *)&key,
                                  sizeof key, rec, (uint8_t *)&row,
                                  sizeof row, &found);
```

### Asynchronously

A thread defines queries on transactions, as many as it likes, sends
them all at once, and polls for the replies:

- `send_queries(force)` (`ic_apid_conn_send`) sends everything defined
  and every commit and rollback asked for, one write per data node.
- `poll(ms)` (`ic_apid_conn_poll`) waits up to `ms` for replies and
  completes the queries they finish.
- `flush(ms, force)` is both.

A completed query goes to the connection's executed list, taken with
`get_next_executed_query`, or, if it was defined with a callback, has
its callback called (section 9). A program can keep many transactions
in flight on one connection, and that is where the throughput is: the
`pipeline` example keeps 32 single-row transactions in flight.

**`force`**: without it, a send may be held back for a moment to go
with other threads' signals on the same link, never longer than the
adaptive send allows; a thread that goes on to poll loses nothing by
leaving it off. With it, the send happens now.

### Through an executor

A program whose work arrives on threads of its own, such as a server
with a thread per request, cannot give each its own connection: there
are at most 4 711, and a thread that sends one call at a time pays a
whole round's costs for each. An **executor** is a thread of the
library's, with a connection, that runs the requests of any number of
threads, and sends together whatever it admits at once.

- Start one with `Executor::start(&global, &options)`
  (`ic_apid_executor_start`), and give each thread its own submitter:
  `executor.submitter()`, or a clone of one
  (`ic_apid_executor_submitter`).
- Bind tables through the submitter (`table_bind`,
  `ic_apid_submitter_table_bind`), and describe each kind of operation
  once as a shape: a table, or a unique index of it, and its records
  (`OpShape::new`, `ic_op_shape_create`).
- A request is a transaction of operations of those shapes, with their
  rows (`Request`, `ic_request_create`, `ic_request_add_read`,
  `ic_request_add_write`, and `ic_request_key_row` to fill a key).
  `execute` (`ic_apid_submitter_execute`) runs it and blocks until it
  has ended: the rows read are in its operations, each operation says
  how it went, and the call returns 0 if the transaction committed.
  Keep the request and run it again with new keys.

```rust
let mut req = Request::with_op(KeyOp::read(&shape, ReadKind::Committed));
req.ops_mut()[0].key_row_mut().copy_from_slice(&key);
sub.execute(&mut req)?;
match req.ops()[0].error() {
  Some(e) if e.code as u32 == key_op::IC_NDB_ERROR_NO_SUCH_ROW => {
    // no such row
  }
  Some(e) => return Err(e),
  None => row.copy_from_slice(req.ops()[0].attr_row()),
}
```

```c
IC_REQUEST *req;
uint32_t op;
size_t len;

ic_request_create(&req);
ic_request_add_read(req, shape, IC_READ_KIND_COMMITTED, &op);
memcpy(ic_request_key_row(req, op, &len), &key, sizeof key);
if ((ret = ic_apid_submitter_execute(sub, req)) != 0)
  goto error;
ret = ic_request_op_error(req, op);
if (ret == IC_NDB_ERROR_NO_SUCH_ROW)
  /* no such row */;
else if (ret != 0)
  goto error;
else
  memcpy(&row, ic_request_attr_row(req, op, &len), sizeof row);
```

A full executor makes `execute` wait for room; a stopped one refuses
with `IC_ERROR_EXECUTOR_STOPPED` and leaves the request as it was. A
request may carry a deadline (`set_timeout_ms`,
`ic_request_set_timeout_ms`): one that waited past it comes back with
`IC_ERROR_TIMEOUT`, unsent. In Rust a request can also be handed to a
function on the executor's thread when it ends, rather than waited for
(`Submitter::submit` with `Done::Callback`).

Measured on a Mac with two data nodes, 64 threads calling through one
executor read 268 000 rows a second, 36 % more than 64 threads with a
connection each, at half the CPU a call. Both are far from what one
thread does asynchronously on that Mac, pipelining primary key reads
in batches of 200: 1.8 million a second with two batches in flight,
2.6 million with four (`doc/rust/12-performance-model.md`). A blocking
call costs a thread's sleep and wake-up, about 10 µs of CPU, however
it reaches the cluster.

### Scans

A scan reads a whole table, one partition of it, or ranges of an
ordered index, in batches: one receiver per fragment scanned at once,
each bringing a batch of rows at a time. A receiver is asked for its
next batch only once the program has handed back the last, so the
program sets the pace, and a locking scan's rows stay locked until
their batch is handed back.

- Make a scan once over a table and a record (`create_scan`,
  `ic_apid_scan_create`), and start a run of it as often as you like
  (`start_scan`, `ic_apid_conn_start_scan`), with its arguments
  (`ScanArgs`, `ic_scan_args_init`): the lock (committed, shared or
  exclusive), the batch size, one partition, and `timeout_ms`: a run
  still going that long after its start is closed with
  `IC_ERROR_TIMEOUT`. A program run on the data nodes (section 6) can
  pass over the rows the application does not want, so that only the
  others travel.
- **Row by row**: `next_row` (`ic_apid_conn_next_row`) reads the next
  row into the scan's row, handing each batch back as it goes and
  polling while it waits; it says false at the end, or gives the
  scan's error. Other queries and scans of the connection are served
  meanwhile.
- **A batch at a time**: complete batches go on the ready list
  (`get_next_scan_batch`), or to the scan's callback; read a batch's
  rows with `next_scan_row` and hand it back with `release_scan_batch`.
- **Through an executor**: a thread with no connection describes the
  scan as a shape (`ScanShape::new`, `ic_scan_shape_create`), makes a
  reader of it (`ScanReader::new`, `ic_scan_reader_create`), runs it
  with `submitter.scan` (`ic_apid_submitter_scan`) and reads the rows
  with the reader's `next_row` (`ic_scan_reader_next_row`). A slow
  reader stalls only its own scan. A committed read may set
  `read_ahead`, so that a receiver fetches its next batch while the
  reader reads the last, at the cost of twice the memory.

```rust
conn.start_scan(scan, &ScanArgs::default())?;
while conn.next_row(scan)? {
  let row = conn.scan_row(scan);
  // ... use the row ...
}
```

```c
IC_SCAN_ARGS args;
bool more;
size_t len;

ic_scan_args_init(&args, sizeof args);
if ((ret = ic_apid_conn_start_scan(conn, scan, &args)) != 0)
  goto error;
while ((ret = ic_apid_conn_next_row(conn, scan, &more)) == 0 && more)
{
  const uint8_t *row = ic_apid_scan_row(conn, scan, &len);
  /* ... use the row ... */
}
if (ret != 0)
  goto error;
```

**Index scans.** A scan of an ordered index reads the rows whose
indexed columns lie in the ranges given. Make it once with the index, a
key record holding the index's columns, and the record the rows are
read into (`create_index_scan`, `ic_apid_index_scan_create`), and add
each run's ranges before starting it (`add_scan_range`,
`ic_apid_conn_add_scan_range`). A range is a low and a high row, laid
out by the key record, and a `ScanRange` (`IC_SCAN_RANGE`, filled by
`ic_scan_range_init`) that says how many of the index's leading
columns each bound takes from its row (0 for no bound on that side),
whether each bound is in the range, and the range's number, 0 to
4 095. Bounds compare as the index orders its rows, column by column,
and a NULL in a bound comes before every value. A run given no range
reads the whole index.

- **In order**: `ordered` in the arguments merges the fragments' rows
  into the index's order, `descending` from the high end. Character
  columns compare in their collation's order, as the data nodes
  describe it. An ordered run is read row by row.
- **Several ranges**: `scan_range_no` (`ic_apid_scan_range_no`) gives
  the number of the range the row last read is in. An ordered run
  gives its rows range by range, so the numbers must rise in the order
  the ranges were added (`IC_ERROR_BAD_RANGE`, 7163, as for a range
  that cannot be sent).
- **One partition**: a run reads one partition alone when every range
  fixes the table's distribution key, its low and high bound taking
  the same values for it, and every range falls in the same partition,
  one the library can work out (not, for instance, for a key in one of
  the collations section 13 names). On a table made with
  `COMMENT="NDB_TABLE=PARTITION_HASH=base:detail:fanout"`, ranges
  that fix only the first `base` columns of the primary key, the same
  in every range, read the fanout's partitions for that base alone.
- **Through an executor**: a shape over the index
  (`ScanShape::new_index`, `ic_scan_shape_create_index`), and the
  ranges added to the reader (`add_range`, `ic_scan_reader_add_range`;
  `range_no`, `ic_scan_reader_range_no`).

The `range_scan` example reads ranges of an index in order, from either
end; `scan_executor` does so from four threads through an executor.

**Updating and deleting rows a scan finds.** Start a locking scan on a
transaction (`ScanArgs::trans`, `IC_SCAN_ARGS`' `trans`), and act on
the row last read: `lock_scan_row`, `update_scan_row` or
`delete_scan_row` (`ic_apid_conn_lock_scan_row` and so on) define a
query on the transaction that takes the row's lock over and locks,
updates or deletes it. The query is one made with `create_query` over
the scanned table, with no program and no reads after (section 6); one
through a unique index, or with either, is refused
(`IC_ERROR_NOT_SUPPORTED`, 7127). An update takes its values from the
query's attribute row, and its key from the scan. A batch handed back
asks for more only once its rows' takeovers have completed, so the
locks never go before the changes are in. Commit the transaction once
the scan is done.

Close a run early with `close_scan` (`ic_apid_conn_close_scan`), or a
reader's with `close` (`ic_scan_reader_close`). The run stops at once,
without waiting for the batches on their way, whose rows are dropped;
a locking scan on a transaction that goes on first waits for its
takeovers to be confirmed, so that each holds its lock. A batch kept
too long ends the scan with 296; a lock waited for too long with 274
or 266; the failure of the coordinator's node with 4028; six minutes
without a word from the coordinator, while the run waits for it to
start, to send a batch or to confirm the stop, with 4012, whose
outcome is unknown (section 10). All are temporary: start the scan
again.

## 6. Programs: conditions and updates on the data nodes

A program, in this section and in the API's names (`Program`,
`IC_PROGRAM`), is not the application but a piece of code it builds,
which runs in the data node on the row an operation holds there:

- a **scan's filter**, which passes over the rows it does not want, so
  that only the others travel;
- a **key operation's condition**, which refuses the operation when the
  row does not meet it, such as an update that only happens while a
  column still has the value the application read;
- an **update's assignments**, worked out from the row, such as adding
  to a counter without reading it first;
- a **write's** condition and assignments, on the row the write finds
  and, where it asks, on the row it makes ("Programs on a write"
  below).

**Building one.** A builder over a table makes values and conditions
bottom-up, each giving an id, and compiles them into a program:

- values: a column, `column(id)`; a constant, `constant(&rec, row, id)`,
  the value column `id` has in a row laid out by `rec`; an integer,
  `integer(n)`; an input, `input(n)`; `add(a, b)`, `subtract(a, b)`,
  `multiply(a, b)`, `divide(a, b)` and `remainder(a, b)`
  ("Arithmetic" below); and the bitwise ones, `bit_and(a, b)`,
  `bit_or(a, b)`, `bit_xor(a, b)`, `bit_not(a)`, `shift_left(a, count)`
  and `shift_right(a, count)` ("Bitwise values" below);
- conditions: `compare(cmp, a, b)` with `Cmp::Eq`, `Ne`, `Lt`, `Le`,
  `Gt` and `Ge` (`IC_CMP_EQ` and so on), `is_null(a)` and
  `is_not_null(a)`, `like(a, pattern)` and `not_like(a, pattern)`
  ("Patterns" below), `bit_test(test, a, mask)` on a `BIT` column
  ("The bits of a BIT column" below), `inserts()`, true on a row a
  write makes ("Programs on a write" below), joined by `and(x, y)`,
  `or(x, y)` and `not(x)`;
- assignments, for an update or a write: `assign(column, value)`, and
  `assign_if(column, value, cond)` for one that happens only where its
  own condition holds. A column is assigned once, or by `assign_if`
  alone any number of times: those are tried in the order given, so
  the last whose condition is true stands;
- checks, for a key operation: `refuse_unless(cond, code)`, a condition
  the row must meet and the code of your own the operation fails with
  when it does not, and `refuse_if(cond, code)`, a condition the row
  must not meet ("Checks" below);
- outputs: `output(n, value)`, a number the program gives back to the
  operation that ran it ("Outputs" below);
- a place to stop, for a scan: `stop_after(cond)`, the row after which
  a fragment is read no further ("A fragment's last row" below);
- then `finish(Some(top))`, or `finish(None)` for a program that only
  assigns (`ic_program_builder_finish`,
  `ic_program_builder_finish_no_condition`).

```rust
// val > input 0 AND name IS NOT NULL, as a scan's filter
let mut b = ProgramBuilder::new(&table);
let val = b.column(val_id);
let limit = b.input(0);
let above = b.compare(Cmp::Gt, val, limit);
let name = b.column(name_id);
let named = b.is_not_null(name);
let both = b.and(above, named);
let filter = b.finish(Some(both))?;
conn.set_scan_program(scan, Some(&filter))?;
conn.set_scan_input(scan, 0, 100)?;
```

```c
IC_PROGRAM_BUILDER *b;
IC_PROGRAM *filter;
IC_PROGRAM_COND above, named;

ret = ic_program_builder_create(table, &b);
above = ic_program_compare(b, IC_CMP_GT, ic_program_column(b, val_id),
                           ic_program_input(b, 0));
named = ic_program_is_not_null(b, ic_program_column(b, name_id));
ret = ic_program_builder_finish(b, ic_program_and(b, above, named),
                                &filter);
ic_program_builder_free(b);
ret = ic_apid_conn_set_scan_program(conn, scan, filter);
ret = ic_apid_conn_set_scan_input(conn, scan, 0, 100);
```

In C a value or condition the builder could not make, from a null
handle or an unknown comparison, is `IC_PROGRAM_NONE`, which the finish
refuses with `IC_ERROR_BAD_PROGRAM` (7165), so the steps need no check
each.

**Made once, run many times.** A program is shared by any number of
operations; only its inputs change from one to the next, up to 16
integers (`IC_PROGRAM_INPUTS`), compared with an integer column or added
to one. Each query, operation or scan holds its own 16, 0 until set and
kept until changed. A constant from a row stays in the program, so a
value that changes between operations belongs in an input.

**Where a program goes.**

- On a connection a query or a scan keeps it until it is changed:
  `query.set_program(Some(&p))` and `conn.set_scan_program(scan,
  Some(&p))` (`ic_apid_query_set_program`,
  `ic_apid_conn_set_scan_program`), `None` or NULL to take it off; the
  inputs with `set_input` and `set_scan_input`
  (`ic_apid_query_set_input`, `ic_apid_conn_set_scan_input`).
- Through an executor a shape takes it: `shape.with_program(&p)`
  (`ic_op_shape_with_program`, `ic_scan_shape_with_program`) makes a
  shape of the same records that runs it. The inputs are set on each
  operation (`KeyOp::set_input`, `ic_request_set_input`) or on the
  reader (`ScanReader::set_input`, `ic_scan_reader_set_input`).
- A program goes on key reads, updates, writes and deletes and on
  scans, and one that assigns only on an update or a write. A program
  on an insert or on a scanned row taken over is refused when the
  operation is defined (`IC_ERROR_NOT_SUPPORTED`, 7127).
- A read, an update and a delete through a unique index take a
  program as those by primary key do, set on a query made with
  `create_unique_query` or a shape made with `OpShape::new_unique`
  (`ic_apid_query_create_unique`, `ic_op_shape_create_unique`): the row
  is found through the index and the program runs on it, with its
  checks, its outputs and an update's reads after. A key the index
  does not hold is 626, as without a program. A program may assign an
  indexed column, which the update's own values may not: the data node
  keeps the index, and a value another row has fails with 893. A
  write through an index is refused with a program as without.

**When the condition does not hold**, a scan passes the row over. A key
operation is refused: with 7500 where it aborts on error, which rolls
its transaction back, and with 626, as if there were no row, where it
ignores errors. A comparison with a NULL is unknown, as in SQL, and only
a condition that is true lets the row through. A conditional update is
a program with a condition only, the new values in the attribute row
as for any update.

**Checks: codes of your own.** A program's one condition says only
that the row missed it. A check is a condition with a code of the
application's own, 6000 to 6999 (`IC_NDB_ERROR_OWN_FIRST` to
`IC_NDB_ERROR_OWN_LAST`), and a program may have several:
`b.refuse_unless(cond, code)` (`ic_program_refuse_unless`). They are
made in the order given, before the program's condition and its
assignments, and the operation fails with the code of the first its row
misses, so the application knows which without reading the row. A
check that is unknown, from a NULL, is missed.

`b.refuse_if(cond, code)` (`ic_program_refuse_if`) is the check the
other way round: the operation fails with the code if the condition is
true. The two differ for a NULL. With a `balance` that is NULL,
`refuse_if(balance < 5)` lets the row through, since it is not known
to be below 5, and `refuse_unless(balance >= 5)` refuses it, since it
is not known to be 5 or more. Use the one whose answer for a NULL is
the one you want.

```rust
// Take input 1 from val, if the row's code is input 0 and val is enough.
let mut b = ProgramBuilder::new(&table);
let code = b.column(code_id);
let caller = b.input(0);
let ours = b.compare(Cmp::Eq, code, caller);
let val = b.column(val_id);
let amount = b.input(1);
let enough = b.compare(Cmp::Ge, val, amount);
b.refuse_unless(ours, 6001);
b.refuse_unless(enough, 6002);
let left = b.subtract(val, amount);
b.assign(val_id, left);
let take = b.finish(None)?;
```

```c
ret = ic_program_refuse_unless(
    b, ic_program_compare(b, IC_CMP_EQ, ic_program_column(b, code_id),
                          ic_program_input(b, 0)), 6001);
ret = ic_program_refuse_unless(
    b, ic_program_compare(b, IC_CMP_GE, ic_program_column(b, val_id),
                          ic_program_input(b, 1)), 6002);
ret = ic_program_assign(
    b, val_id, ic_program_subtract(b, ic_program_column(b, val_id),
                                   ic_program_input(b, 1)));
ret = ic_program_builder_finish_no_condition(b, &take);
```

A check's code is the operation's error whatever its abort option, and
the option alone decides what becomes of the transaction: where the
operation aborts on error the transaction rolls back and says the code,
where it ignores errors the operation fails alone with it. A row that
is not there is still 626. The library knows nothing of what a code
means: every one is a user error, permanent. A code outside the range
fails the finish (`IC_ERROR_BAD_PROGRAM`). The range is the one NDB
keeps for applications, all of it, as in the C++ NDB API; the
library's own code for a missed condition, 7500
(`IC_NDB_ERROR_CONDITION`), is outside it. Checks are for key operations, reads, updates
and deletes by primary key or through a unique index: a scan would
end on such a code, so it refuses a program that has them
(`IC_ERROR_NOT_SUPPORTED`).

Where the transaction rolls back, every operation of it still waiting
fails with the code too, as with any error that rolls a transaction
back. The transaction's error says why it rolled back; the code on
another operation does not say that operation's own check was missed.

The data node ends a program that runs too long on a row and fails the
operation with 886, whatever the program would have said. It counts
what a program runs, a test of a column for more than an instruction on
registers, up to about 16 000. The builder limits a program's length,
not what it runs, so it takes programs that come to it: of checks of a
column against a constant that all pass, 2600 ran and 2700 did not
(RonDB 26.10.1, 2026-11-23).

**Arithmetic.** `add`, `subtract`, `multiply`, `divide` and
`remainder` work on integers of 64 bits and stand wherever a value
does: compared in a condition, or assigned to an integer column of 32
or 64 bits. A NULL in gives a NULL out. The rows whose `id` input 0
divides, and `price` raised by input 1 percent:

```rust
let id = b.column(id_column);
let by = b.input(0);
let over = b.remainder(id, by);
let zero = b.integer(0);
let divides = b.compare(Cmp::Eq, over, zero);

let price = b.column(price_id);
let percent = b.input(1);
let hundred = b.integer(100);
let part = b.multiply(price, percent);
let rise = b.divide(part, hundred);
let raised = b.add(price, rise);
b.assign(price_id, raised);
let program = b.finish(Some(divides))?;
```

```c
IC_PROGRAM_VALUE over = ic_program_remainder(
    b, ic_program_column(b, id_column), ic_program_input(b, 0));
IC_PROGRAM_COND divides = ic_program_compare(
    b, IC_CMP_EQ, over, ic_program_integer(b, 0));
IC_PROGRAM_VALUE price = ic_program_column(b, price_id);
IC_PROGRAM_VALUE part =
    ic_program_multiply(b, price, ic_program_input(b, 1));
IC_PROGRAM_VALUE rise =
    ic_program_divide(b, part, ic_program_integer(b, 100));
ic_program_assign(b, price_id, ic_program_add(b, price, rise));
ret = ic_program_builder_finish(b, divides, &program);
```

- A division is of integers: what is over is dropped, so 45 divided by
  7 is 6 and -45 by 7 is -6. `remainder` gives what is over, with the
  sign of what was divided: 3 and -3.
- A divisor of 0 fails. An integer of 0 fails the finish
  (`IC_ERROR_BAD_PROGRAM`); a 0 a row or an input gives fails the
  operation with 887, and ends a scan with it.
- A result that does not fit 64 bits fails the operation with 854: a
  sum, a difference or a product too great, and the least signed
  number divided by -1.
- A value of an unsigned column is unsigned, so a BIGINT UNSIGNED of
  18446744073709551615 halved is 9223372036854775807. With a signed
  value below 0 the result is signed where it is below 0: such a 3
  times -45 is -135. Integers and inputs are signed.
- A sum, a product and a division are made even where their answer is
  not needed: `is_not_null` of a division by an input of 0 fails as
  any other use of it does.

**Patterns.** `like(column, pattern)` is SQL's LIKE and
`not_like(column, pattern)` its NOT LIKE, conditions as a comparison is
one, on a scan's filter or an operation's condition or check. The data
node does the matching, so rows that do not match are never sent. The
rows whose `name` starts with `r1`:

```rust
let name = b.column(name_id);
let starts = b.like(name, b"r1%");
let filter = b.finish(Some(starts))?;
```

```c
IC_PROGRAM_VALUE name = ic_program_column(b, name_id);
ret = ic_program_builder_finish(
    b, ic_program_like(b, name, (const uint8_t *)"r1%", 3), &filter);
```

- In the pattern `%` stands for any characters, none too, and `_` for
  exactly one, of one byte or of several. A `\` before `%`, `_` or
  `\` makes it that character: `100\%` matches `100%` only. There is
  no choosing another escape character.
- The column is one of characters or of bytes: `CHAR`, `VARCHAR`,
  `BINARY` and `VARBINARY` of any length. Another kind, a `TEXT` or a
  `BLOB` among them, fails the finish (`IC_ERROR_NOT_SUPPORTED`), as a
  value that is no column does.
- The pattern is bytes in the column's character set, with no length
  before them, and is copied. UTF-8 is right for a `utf8mb4` column,
  and for any column while the pattern is ASCII.
- The column's collation says which characters are the same, as in
  MySQL: under `utf8mb4_general_ci` the pattern `r1%` matches `R12` and
  `SMORGAS` matches `smörgås`; a `VARBINARY` matches byte for byte.
- The spaces a `CHAR` is filled with are no part of its value: `abc`
  matches a `CHAR(6)` holding `abc`, and `abc   ` does not.
  The zero bytes a `BINARY` is filled with are part of it, as in
  MySQL: `ab` does not match a `BINARY(4)` holding `ab`, and `ab%`
  does.
- A NULL column is unknown to both, so neither `like` nor `not_like`
  finds its row; `is_null` does.
- A pattern is not empty (`IC_ERROR_BAD_PROGRAM` at the finish): for
  the rows whose column is empty, compare it with an empty constant.
  It is 65 535 bytes at most.

**The bits of a BIT column.** A `BIT` column does not go into a
register, so its bits are tested where it lies, against a mask:
`bit_test(test, column, mask)` is a condition, and `test` one of

| `BitTest` | C | true where |
|---|---|---|
| `AllSet` | `IC_BITS_ALL_SET` | every bit of the mask is set in the column |
| `NotAllSet` | `IC_BITS_NOT_ALL_SET` | some bit of the mask is not set |
| `NoneSet` | `IC_BITS_NONE_SET` | no bit of the mask is set |
| `AnySet` | `IC_BITS_ANY_SET` | some bit of the mask is set |

The mask is a `constant` of the column, or of another `BIT` column of
its length: fill the column in a row as you fill it to write, and the
bits set there are the mask. In SQL the four are `(c & m) = m`,
`(c & m) <> m`, `(c & m) = 0` and `(c & m) <> 0`.

- Only a `BIT` column is tested so (`IC_ERROR_NOT_SUPPORTED` at the
  finish for another). The bits of an integer column are tested with
  the bitwise values and a comparison.
- A NULL column is unknown to all four, and so is a NULL mask: `not`
  of a test does not find the row either; `is_null` does.
- A mask of no bits is a mask: every column has all of its bits, and
  none of them.

**Outputs.** A program can give numbers back: what it worked out on
the row, at the data node, without the columns it came from being
read. There are 16 outputs, 0 to 15, each a 64-bit integer.
`output(n, value)` (`ic_program_output`) gives output `n` a value once
the program's condition has passed.

```rust
// Where val > 50: output 0 = val * 3, and val = val + 1.
let v = b.column(val);
let fifty = b.integer(50);
let top = b.compare(Cmp::Gt, v, fifty);
let three = b.integer(3);
let thrice = b.multiply(v, three);
b.output(0, thrice);
let one = b.integer(1);
let more = b.add(v, one);
b.assign(val, more);
let program = b.finish(Some(top))?;
```

What ran the program has them afterwards:

| Ran by | Read with | In C |
|---|---|---|
| a query, by key | `query.output(n)` once it has completed | `ic_apid_query_output` |
| a scan on a connection | `conn.scan_output(scan, n)`, for the row last read | `ic_apid_scan_output` |
| a `KeyOp` of a request | `op.output(n)` after the run | `ic_request_output` |
| a `ScanReader` | `reader.output(n)`, for the row last read | `ic_scan_reader_output` |

Each gives `None` (false in C) for an output the program does not
write, before there is a row, and for an operation that failed or
whose row the program refused. A read, an update, a delete and a scan
all take a program with outputs; nothing is set on the operation to
ask for them.

- The outputs are worked out before the assignments, so a column read
  for one is as the row had it. What an update left is read with reads
  after, as before.
- A value that is NULL is no output: the program fails (878). Test it
  with `is_null` in the condition, or give the output from a column
  that is never NULL.
- An output is given once in a program, and its number is 0 to 15
  (`IC_ERROR_BAD_PROGRAM` at the finish).
- `Program::outputs()` (`ic_program_outputs`) says which a program
  writes, a bit each.
- Each output costs three words in the reply, for each row.

**Programs on a write.** A write updates the row if it is there and
inserts it if it is not, and a program on one has two ways to go.

- As it stands, the program runs only where the row is there, as on an
  update: its condition can refuse the write, its assignments are
  made, and the write's own values are written after them. Where the
  row is not there the program is left out altogether: the row is
  inserted with the write's values, whatever the program's condition
  would have said.
- With `program_on_insert` (`WriteKeyArgs::program_on_insert`,
  `KeyOp::set_program_on_insert`; in C the field of
  `IC_WRITE_KEY_ARGS` and `ic_request_set_program_on_insert`), the
  program runs on the row the write inserts too. It finds that row
  filled with its columns' defaults, NULL where a column has none; the
  write's own values go in after the program, as on an update. A
  program that refuses there leaves no row.

`inserts()` (`ic_program_inserts`) tells the two rows apart: true on a
row the write makes, false on one it found, and never unknown. A
counter that starts at its first step:

```rust
// val = input 0 on a new row, val + input 0 on one that was there
let mut b = ProgramBuilder::new(&table);
let val = b.column(val_id);
let step = b.input(0);
let sum = b.add(val, step);
let is_new = b.inserts();
let was_there = b.not(is_new);
b.assign_if(val_id, step, is_new);
b.assign_if(val_id, sum, was_there);
let counter = b.finish(None)?;
query.set_program(Some(&counter))?;
query.set_input(0, 5)?;
let args = WriteKeyArgs {
  kind: WriteKind::Write,
  program_on_insert: true,
  ..WriteKeyArgs::default()
};
conn.write_key(qid, tid, &args)?;
```

```c
IC_PROGRAM_VALUE val = ic_program_column(b, val_id);
IC_PROGRAM_VALUE step = ic_program_input(b, 0);
IC_PROGRAM_COND is_new = ic_program_inserts(b);
ret = ic_program_assign_if(b, val_id, step, is_new);
ret = ic_program_assign_if(b, val_id, ic_program_add(b, val, step),
                           ic_program_not(b, is_new));
ret = ic_program_builder_finish_no_condition(b, &counter);
ret = ic_apid_query_set_program(conn, query, counter);
ret = ic_apid_query_set_input(conn, query, 0, 5);

ic_write_key_args_init(&args, sizeof(args));
args.kind = IC_WRITE_KIND_WRITE;
args.program_on_insert = 1;
ret = ic_apid_conn_write_key(conn, query, trans, &args);
```

- The write's attribute row must hold the key columns as well as the
  values, as for any write: they are what the insert is made of. Leave
  out of it the columns the program assigns, or the write's value goes
  in over the program's.
- A column the program reads on a new row holds its default. Without a
  default it is NULL: a sum with it is NULL, and a comparison unknown.
- The instructions that work in memory ("Memory" below) do so on a new
  row too: a column read into memory is its default, or NULL, and
  `write_column_from_memory` puts a whole column into the row that is
  made. `append_column_from_memory` is for a row that is there: on a
  new row the write fails with 888 and makes no row. Leave
  `write_column_part` to rows that are there as well: a new row's
  column is NULL unless it has a default, and that instruction is not
  for a NULL column.
- A `NOT NULL` column with no default must be given a value, by the
  write or by the program, or the insert fails.
- Without `program_on_insert`, a write that inserted read nothing once
  it had: its outputs are none (`output(n)` gives `None`), its columns
  read after are not filled, and `result_len()` is 0. With it, both
  come back as on an update.
- `inserts()` is false wherever the program is not running on a new
  row: on an update, a read, a delete or a scan, and on a write
  without `program_on_insert`.
- A constant that `assign` always assigns, with no condition, is not
  worked out by the program: it is written after it, with the write's
  values, and so would go into an inserted row even where the program
  is left out. A write with such a program must ask for
  `program_on_insert` (`IC_ERROR_NOT_SUPPORTED` when the operation is
  defined otherwise); or put the constant in the write's own row.
- Only a write with a program can ask for `program_on_insert`
  (`IC_ERROR_NOT_SUPPORTED` when the operation is defined). An insert
  takes no program at all, and neither does a write through a unique
  index.

**A fragment's last row.** A scan that has found what it looks for
need not read the rest: `stop_after(cond)` (`ic_program_stop_after`)
names the row to stop after. The first row of a fragment that passes
the program's condition and has `cond` true is returned, and the data
node reads that fragment no further.

```rust
// The rows whose val is not 3, up to the first whose id is 150 or more.
let v = b.column(val);
let three = b.integer(3);
let top = b.compare(Cmp::Ne, v, three);
let i = b.column(id);
let from = b.integer(150);
let stop = b.compare(Cmp::Ge, i, from);
b.stop_after(stop);
let filter = b.finish(Some(top))?;
```

- It stops a fragment, not the scan. The other fragments go on, each
  to a last row of its own, so a scan of a table of eight partitions
  may return eight such rows. Where one row is wanted, scan one
  partition (`ScanArgs::partition`, or a range that fixes it), or
  count the rows yourself and close the scan.
- The row that stops a fragment is returned: there is no stopping at a
  row that is not. The condition is tested only on rows that pass the
  program's own, so a row the filter refuses stops nothing.
- A fragment has its rows in no order you can count on in a table
  scan. In a scan of an ordered index each fragment has them in the
  index's order, so "up to the first id of 150 or more" means what it
  says there.
- A condition that is unknown, from a NULL, does not stop it.
- A program has one such condition (`IC_ERROR_BAD_PROGRAM` at the
  finish for a second).
- A key operation runs the program as if this were not said: the
  condition is not worked out there, so it cannot fail one.
- A continuous scan does not take the program
  (`IC_ERROR_NOT_SUPPORTED` when it is started): RonDB 26.10 aborts
  the data node on it. `Program::stops()` (`ic_program_stops`) says
  whether a program is one.

**Bitwise values.** `bit_and`, `bit_or`, `bit_xor`, `bit_not`,
`shift_left` and `shift_right` work on integers of 64 bits, as the sums
do, and stand wherever a value does: compared in a condition, or
assigned to an integer column of 32 or 64 bits. A NULL in gives a NULL
out. The rows whose `flags` have every bit of input 0:

```rust
let flags = b.column(flags_id);
let mask = b.input(0);
let masked = b.bit_and(flags, mask);
let all_set = b.compare(Cmp::Eq, masked, mask);
let filter = b.finish(Some(all_set))?;
```

```c
IC_PROGRAM_VALUE flags = ic_program_column(b, flags_id);
IC_PROGRAM_VALUE mask = ic_program_input(b, 0);
IC_PROGRAM_VALUE masked = ic_program_bit_and(b, flags, mask);
ret = ic_program_builder_finish(
    b, ic_program_compare(b, IC_CMP_EQ, masked, mask), &filter);
```

- A shift's count is 0 to 63. An integer that is not fails the finish
  (`IC_ERROR_BAD_PROGRAM`); a count a row or an input gives that is not
  fails the operation with 891.
- A shift right keeps the sign of a signed value, so -12 shifted by 2
  is -3. A value of an unsigned column is unsigned, and is filled with
  zeros. The count's sign counts as the value's does: a signed value
  shifted by a count from an unsigned column is taken as unsigned and
  filled with zeros too, so -12 shifted by such a 2 is
  0x3FFFFFFFFFFFFFFD. Integers and inputs are signed.
- A shift is made even where its answer is not needed: `is_not_null` of
  a shift by a count that is none fails as any other use of it does.
- `bit_not` inverts all 64 bits: of 12 it gives -13.

**Instructions: programs with loops.** What a condition and its
assignments cannot say, a loop first of all, is written an instruction
at a time with an `InstructionBuilder` (`ic_instructions_create`). You
say what goes into which of eight registers, numbered 0 to 7, where the
labels stand, and which instruction jumps to which. Its `finish` gives
a program as the other builder's, set on a query, a scan or a shape the
same way, with the same inputs.

- registers: `read_column(reg, column)` for an integer column,
  `read_input(reg, n)`, `set_integer(reg, value)`, `set_null(reg)`;
  `add(dest, a, b)`, `subtract(dest, a, b)`, and
  `add_integer(dest, src, k)` and `subtract_integer(dest, src, k)` for
  a constant up to 65535 in one instruction; `multiply`, `divide` and
  `remainder` (`dest, a, b`) and their `_integer` forms the same way,
  a division by an integer of 0 failing the finish;
- bits: `bit_and`, `bit_or`, `bit_xor` (`dest, a, b`), each with an
  `_integer` form as the sums have, `bit_not(dest, src)`, and
  `shift_left` and `shift_right` by a register's count or, as
  `shift_left_integer` and `shift_right_integer`, by a count of 0 to
  63;
- `write_column(column, reg)` into an integer column of 32 or 64 bits,
  on an update or a write only;
- `load_op_type(reg)`: what the operation is doing to the row, as
  "Programs on a write" has it: `IC_OP_TYPE_INSERT` (2) on a row a
  write makes, `IC_OP_TYPE_UPDATE` (1) on one a write or an update
  found. It is what `inserts()` tests;
- labels: `label()` makes one, `place(label)` puts it before the next
  instruction, once. A label is good in the builder that made it and
  refused in another;
- jumps: `jump(label)`, `jump_if(cmp, a, b, label)` on two registers,
  `jump_if_null(reg, label)` and `jump_if_value(reg, label)`. A jump to
  a label placed before it goes backwards, which is a loop;
- patterns: `jump_if_like(column, pattern, label)` and
  `jump_if_not_like(column, pattern, label)`, on a column of characters
  or of bytes and not on a register, the pattern as "Patterns" has it.
  A NULL column takes neither jump and goes on;
- columns compared where they are, of any type, a string, a decimal or
  a date among them, which no register holds:
  `jump_if_column(cmp, column, rec, row, label)` compares the column
  with its own value in `row`, a row you have filled as you fill one
  to write, laid out by `rec`; the value is copied when the instruction
  is written. `jump_if_columns(cmp, a, b, label)` compares two columns
  of one type, length, precision, scale and collation. Both read the
  column first, so `Cmp::Lt` jumps where the column is the lesser, and
  characters compare by the column's collation. A NULL column goes on
  and does not jump, whatever the comparison; a NULL value in the row
  is refused at the finish. `jump_if_column_null(column, label)` and
  `jump_if_column_value(column, label)` tell a NULL column from one
  that holds a value;
- the bits of a `BIT` column: `jump_if_bits(test, column, rec, row,
  label)`, the mask the column's value in `row`, the tests those of
  "The bits of a BIT column". A NULL column goes on;
- `copy(dest, src)`, a register into another, NULL or unsigned as it
  is; and `jump_if_integer(cmp, reg, k, label)`, a register compared
  with an integer of 0 to 63 in one instruction, where `jump_if` needs
  the integer in a register of its own;
- outputs: `write_output(n, reg)`, output `n` = the register, as
  "Outputs" has them and read back the same ways. The operation reads
  back every output the program has an instruction for, so write each
  on every way through the program that accepts: one left unwritten
  fails the operation (946). A NULL register fails the program (878);
- memory: "Memory" below;
- endings: `accept()`; `accept_last()`, the row passed as its
  fragment's last, as "A fragment's last row" has it, and as `accept()`
  on a key operation; `refuse()`, as a missed condition, 7500 or 626
  by the abort option and a row passed over in a scan; and
  `refuse_with(code)` with a code of your own, 6000 to 6999, on key
  operations only.

This one sets `w` to `val` times `n` by adding, and refuses a negative
`n` with 6001:

```rust
let mut b = InstructionBuilder::new(&table);
let (again, done, negative) = (b.label(), b.label(), b.label());
b.read_column(0, val_id);      // r0 = val
b.read_column(1, n_id);        // r1 = n
b.set_integer(2, 0);           // r2 = the sum
b.set_integer(3, 0);           // r3 = the turns done
b.jump_if(Cmp::Lt, 1, 3, negative);
b.place(again);
b.jump_if(Cmp::Ge, 3, 1, done);
b.add(2, 2, 0);
b.add_integer(3, 3, 1);
b.jump(again);                 // backwards
b.place(done);
b.write_column(w_id, 2);
b.accept();
b.place(negative);
b.refuse_with(6001);
let program = b.finish()?;
```

```c
IC_INSTRUCTION_BUILDER *b;
ret = ic_instructions_create(table, &b);
IC_PROGRAM_LABEL again = ic_instructions_label(b);
IC_PROGRAM_LABEL done = ic_instructions_label(b);
IC_PROGRAM_LABEL negative = ic_instructions_label(b);
ic_instructions_read_column(b, 0, val_id);
ic_instructions_read_column(b, 1, n_id);
ic_instructions_set_integer(b, 2, 0);
ic_instructions_set_integer(b, 3, 0);
ic_instructions_jump_if(b, IC_CMP_LT, 1, 3, negative);
ic_instructions_place(b, again);
ic_instructions_jump_if(b, IC_CMP_GE, 3, 1, done);
ic_instructions_add(b, 2, 2, 0);
ic_instructions_add_integer(b, 3, 3, 1);
ic_instructions_jump(b, again);
ic_instructions_place(b, done);
ic_instructions_write_column(b, w_id, 2);
ic_instructions_accept(b);
ic_instructions_place(b, negative);
ic_instructions_refuse_with(b, 6001);
ret = ic_instructions_finish(b, &program);
ic_instructions_free(b);
```

The library checks what it can when the program is finished: registers,
inputs, columns and codes that are what they must be, every label a
jump goes to placed, and a last instruction that is an ending or a
jump (`IC_ERROR_BAD_PROGRAM`, `IC_ERROR_NO_SUCH_FIELD`,
`IC_ERROR_NOT_SUPPORTED`, and `IC_ERROR_CONDITION_TOO_COMPLEX` for one
too long). The rest is the program's own to get right, and the data
node says so where it is not:

- a register holds nothing to count on before the program puts
  something there, and a column read into one may be NULL. Comparing a
  NULL register fails the operation with 878: test it first with
  `jump_if_null`;
- a loop that does not end, or runs too long, fails the operation with
  886, and a scan ends with it. Each turn of the loop above is four
  instructions: 3996 turns ran and 3997 did not (RonDB 26.10.1,
  2026-11-24).

**Memory.** A program written by instructions has 65 536 bytes of
memory of its own, for each row anew and not zeroed, that it reads
columns of bytes into, works on a register at a time, and writes
columns from. A place in it is a number of bytes from its start, in a
register or, for a load and a store, in the instruction.

- `read_column_to_memory(column, at, size)` reads a column whole. Its
  bytes stand 4 bytes after the place in R`at`, which is a multiple of
  4 and at most 32 968; the 4 bytes before them are the data node's.
  R`size` is how many, and NULL for a NULL column. They are the bytes
  the data node keeps: a `VARBINARY` or `VARCHAR` of up to 255 bytes
  has one length byte first, a longer one two, the low one first, and
  a `BINARY`, a `CHAR` and an integer have none. So an `abcde` read to
  place 0 is `05 61 62 63 64 65` from byte 4 on, and its size 6;
- `read_column_part(column, at, from, count, size)` reads R`count`
  bytes, 1 or more, from byte R`from` on, the length bytes being the
  first. R`size` is how many were read, fewer where the column ends
  before, and NULL for a NULL column and past the column's end. An
  integer column has no parts (875). **On RonDB 26.10.1 a column with
  length bytes is read from its first byte whatever R`from` says**,
  with the size that the part asked for would have; a `BINARY` and a
  `CHAR` are read as asked;
- `load(width, dest, offset)` and `load_at(width, dest, at)` put 1, 2,
  4 or 8 bytes of memory into a register, `MemoryWidth::U8`, `U16`,
  `U32` and `I64` (`IC_MEMORY_U8` and so on): the first three give an
  unsigned value and the last a signed one;
- `store(width, offset, src)` and `store_at(width, at, src)` put a
  register into memory. 1, 2 and 4 bytes are of an unsigned register
  and 8 of a signed one, and another kind fails the operation with 878,
  as a NULL does. `set_integer` and an input make a signed register; a
  load of 1, 2 or 4 bytes and a column that is `UNSIGNED` make an
  unsigned one, and a signed value that is not below 0 added to an
  unsigned one is unsigned. `store_register(offset, src)` stores the 8
  bytes of either kind;
- `copy_to_memory(at, size, bytes)` puts 1 to 32 632 bytes of your own
  there, which go with the program, and their number into R`size`;
  `zero_memory(at, size)` zeroes R`size` bytes;
- `load_size(dest, at)` reads two length bytes as a number, and
  `store_size(at, size)` writes a number of 1 or more as two;
- `write_column_from_memory(column, at, size)` makes the column the
  R`size` bytes that stand 4 bytes after R`at`, a multiple of 4: the
  bytes as the data node keeps them, length bytes first where the
  column has them, and R`size` counting those too. A size of 0 makes
  it NULL, and more than the column holds fails with 842. The 4 bytes
  at R`at` are written over;
- `append_column_from_memory(column, at, size)` appends to a column
  with length bytes. What is appended stands 8 bytes after R`at` with
  length bytes of its own before it, as the column has them, and
  R`size` counts both: to append `!?` to a `VARBINARY(40)`, the bytes
  `02 21 3F` and a size of 3;
- `write_column_part(column, at, size, from)` writes R`size` bytes
  that stand 8 bytes after R`at`, these with no length bytes, into a
  column with length bytes from its byte R`from` on, the column's
  length bytes counted in R`from`. The column grows where they go past
  its end.

The three that write make the program one for updates only, as
`write_column` does. A place that is not in memory, or no multiple of 4
where one is asked for, fails the operation with 877.

**Two things a program must see to itself on RonDB 26.10.1, since the
data node does not and stops, with every other data node that then
reads the row, at a restart too:**

- **what `append_column_from_memory` appends must fit the column.** An
  append that makes the column longer than it may be is taken, and the
  next read of the row stops the data node. Read the column's length
  bytes first and compare;
- **`write_column_part` is not for a NULL column.** Both data nodes of
  a test cluster stopped at the commit. Test with
  `read_column_to_memory`, whose size is then NULL, and write the
  column whole where it is.

An append to a NULL column fails with 829, of nothing with 843, and to
a column of a fixed size with 841, none of which does harm. A place in
a register is not checked for being below 0 by every instruction: a
load or a store at such a place reads or writes outside the program's
memory. Keep places 0 or more.

This appends a line to a `VARBINARY(300)` log where it fits, and
refuses with 6040 where it does not:

```rust
let line = b"\x05\x00 done";              // two length bytes, 5 bytes
let mut b = InstructionBuilder::new(&table);
let (room, full) = (b.label(), b.label());
b.set_integer(0, 0);
b.read_column_to_memory(log_id, 0, 1); // r1 = its bytes, or NULL
b.jump_if_null(1, full);
b.set_integer(2, 302 - 5);             // the most it may be before
b.jump_if(Cmp::Le, 1, 2, room);
b.place(full);
b.refuse_with(6040);
b.place(room);
b.set_integer(0, 400);                 // a place of its own
b.set_integer(3, 408);                 // 8 bytes after it
b.copy_to_memory(3, 4, line);          // r4 = 7
b.append_column_from_memory(log_id, 0, 4);
b.accept();
let program = b.finish()?;
```

**Reading after an update.** An update can read columns back after its
program has run, into a row of their own laid out by a record of their
own: `query.set_reads_after(Some(&rec))` and `query.after_row()`
(`ic_apid_query_set_reads_after`, `ic_apid_query_after_row`); through
an executor, `shape.reading_after(&rec)` (`ic_op_shape_reading_after`)
and the operation's `after_row` (`ic_request_after_row`). A counter is
then one round trip: a program that assigns the column plus input 0,
on an update that reads the column back, the row locked only inside
the data node.

**What the finish refuses**: a comparison or assignment of values of
different types (`IC_ERROR_NOT_COMPARABLE`, 7164), since a constant
must have its column's type, length, precision, scale and collation;
more than eight registers at once, or a program too long
(`IC_ERROR_CONDITION_TOO_COMPLEX`, 7130); a column the table does not
have, or an input beyond 15. Inputs, integers and sums are worked out
in registers, and so is a column compared with or added to one; each
comparison or assignment gives its registers back, and a column
compared with a constant or another column takes none. A program is
for the table its builder was made over, and is refused on another's
operations (`IC_ERROR_BAD_PROGRAM`).

The `conditional_update` example runs an optimistic update, once
committed and once refused with 7500, a counter read back after its
update, a scan with a filter, and an update with two checks, refused
with 6001 and with 6002 and then committed.

## 7. AUTO_INCREMENT and tables without a primary key

**Values are asked for, not filled in.** An insert writes the row as
given. For a table's AUTO_INCREMENT column the application asks for
the next value and puts it in its rows:

```rust
let id = conn.auto_increment(&table)?;
// put id in the key row and the attribute row, then insert as usual
```

```c
uint64_t id;

ret = ic_apid_conn_auto_increment(conn, table, &id);
```

- **Unique across the cluster.** The values come from the table's
  counter in the data nodes, the one MySQL servers take theirs from, so
  no client hands out a value another has, MySQL servers included. They
  are not in order across clients, and values not used are gaps, as
  with MySQL's own.
- **A range per table for the process.** A refill reserves
  `auto_increment_prefetch` values at once, 4 096 by default, in one
  round trip, and the values after it need none. A table may have a
  size of its own (`table.set_auto_increment_prefetch(n)`,
  `ic_table_def_set_auto_increment_prefetch`). Every connection and
  executor of the process takes from the table's one range. The refill
  goes on a connection the library keeps for the counters, so the call
  never sends the application's queries and never runs a callback.
- **Many rows at once**: `auto_increment_block(&table, n)`
  (`ic_apid_conn_auto_increment_block`) gives the first of `n` values a
  step apart, reserved together.
- **A value of the application's own**: after inserting a row with an
  explicit value, `auto_increment_seen(&table, value)`
  (`ic_apid_conn_auto_increment_seen`) moves the counter past it, only
  ever up, so that no client hands it out. MySQL servers do the same
  after theirs. Another client's reserved range is not told, with MySQL
  as with iClaustron, so an explicit value inside one may later be
  handed out again by that client: keep explicit values above the
  counter.
- **The counter as it stands**: `auto_increment_peek(&table)`
  (`ic_apid_conn_auto_increment_peek`), the next value no client has
  reserved; only advisory, out of date once any
  client refills.
- **Step and offset** for the process (`auto_increment_step`,
  `auto_increment_offset` in the global's options), as MySQL's
  `auto_increment_increment` and `auto_increment_offset`: for clusters
  in a replication ring, set as the cluster's MySQL servers are.
- **Through an executor** the submitter has the same calls
  (`ic_apid_submitter_auto_increment` and so on), which may be made
  from a callback on the executor's thread too.
- **Errors.** A temporary error on the counter is tried again inside
  the call, for up to 3.6 s, and then returned. A table without such a
  column is refused (`IC_ERROR_NO_AUTO_INCREMENT`, 7166). The value is
  not checked against the column's type: an AUTO_INCREMENT column wants
  64 bits.

**Tables without a primary key.** The hidden key `$PK` (section 3) is
the table's AUTO_INCREMENT column: an insert takes its value with
`auto_increment`, always one apart whatever the step, and puts it in
its key row. A scan returns it with each row, so a row a scan finds
can be read, updated or deleted by it afterwards, or taken over at
once (section 5).

The `auto_increment` example takes values one at a time and as a
block, inserts an id of its own, and inserts, scans and deletes rows of
a table without a primary key.

## 8. Blob columns

New in 1.1. A BLOB, TEXT, JSON or GEOMETRY column keeps a value's
first bytes in the row, 256 for most types, and the rest in parts in a
table of its own, 2 000 bytes each for a TEXT and 13 948 for a
LONGBLOB, which the client keeps in step. iClaustron reads and writes
such a value whole, by primary or unique key, in the three ways of
section 5. A JSON or GEOMETRY value is MySQL's own binary form, given
and taken as bytes.

**Naming one.** A record that names a blob field says the operation
reads or writes it. The field takes no room in the row and has no null
bit: its value, NULL included, is kept beside the row, by the query, by
an executor's operation, or for the synchronous calls by a holder. In
Rust a field is named by its position in the record, in C by its id, as
every C record call names it. A value is NULL until set.

```rust
let rec = Record::default_for(&table, Some(&[id, code, doc, data]))?;
let at_doc = rec.position_of(doc).ok_or(no_field)?;
let qid = conn.create_query(&table, &key_rec, &rec)?;
let query = conn.query_mut(qid).ok_or(no_field)?;
query.set_blob(at_doc, b"some text")?;
let buf = query.blob_buf_mut(at_data)?; // filled in place
buf.clear();
buf.extend_from_slice(&bytes);
// after a read: query.blob(at_doc)? is Some(&[u8]), or None for NULL
```

```c
uint32_t fields[] = {id, code, doc, data};
uint8_t *buffer;
const uint8_t *value;
size_t len;

ret = ic_record_create_default(table, fields, 4, &rec);
ret = ic_apid_query_create(conn, table, key_rec, rec, &query);
ret = ic_apid_query_set_blob(conn, query, doc, text, text_len);
ret = ic_apid_query_blob_buffer(conn, query, data, n, &buffer);
memcpy(buffer, bytes, n);                /* filled in place */
/* after a read: value is NULL for NULL */
ret = ic_apid_query_blob(conn, query, doc, &value, &len);
```

A buffer keeps its capacity, so a query used again allocates nothing
for its values. A value read is valid until it is set again or the
query is defined again. The values cannot change while the query is
defined or sent: its rounds read them as they go.

**Rounds.** A value with parts takes more than one round trip, each at
most `blob_round_bytes` of part data (1 MiB by default, in the global's
options), a longer value going on in rounds of its own. The library
sends each round as the poll sees the last one done, and the commit
rides on the last round of the transaction's last BLOB query:

- an insert: the row and its parts in one round;
- an update or a write: the old value's length read, locked, beside
  the row's write, then the new parts written and the old ones past
  them deleted;
- a delete: the old values' lengths, then the row and every part; a
  delete from a table with blob columns does this whether its record
  names one or not;
- a locked read: the row with its lock, then the parts;
- a committed read alone in its transaction: the row read committed,
  all for a value without parts; one with parts is read again with a
  shared lock, then its parts, three rounds. Beside other operations,
  or with `set_blob_lock_first(true)`
  (`ic_apid_query_set_blob_lock_first`), it takes the lock first, two
  rounds whatever the value;
- through a unique index: the first round goes through the index with
  the operation's lock and finds the row's primary key, the rest goes
  by it. A read through an index holds its lock to the commit.

A part not there fails a read with 4267 (`IC_NDB_ERROR_BLOB_DAMAGED`),
its transaction going on; a value longer than its column's MySQL type
holds is refused with 4266 (`IC_NDB_ERROR_BLOB_TOO_LONG`) before
anything is sent: 255 bytes for TINYBLOB and TINYTEXT, 65 535 for BLOB
and TEXT, 16 MiB less a byte for the MEDIUM types, 4 GiB less a byte
for the rest.

**A write that finds no row** deletes no part. An insert racing it,
between its length read and its write, can then leave parts past the
value it writes, which are never read, and which no later write or
delete of the row, going by the length it reads, deletes.
`set_blob_probe(true)` (`ic_apid_query_set_blob_probe`) makes such a
write look for them, a round later.

**Through an executor** each `KeyOp` holds its values, with the same
calls (`ic_request_blob`, `ic_request_set_blob` and the like, by
operation); a request of many BLOB operations is one transaction, and
`blob_rounds` in the executor's statistics counts the rounds after each
operation's first.

```rust
let shape = OpShape::new(&table, &key_rec, &values_rec)?;
let mut op = KeyOp::read(&shape, ReadKind::Committed);
put_u32(&key_rec, op.key_row_mut(), id, 1)?;
let mut request = Request::with_op(op);
submitter.execute(&mut request)?;
let data = request.ops()[0].blob(at_data)?;
```

```c
ret = ic_op_shape_create(table, key_rec, values_rec, &shape);
ret = ic_request_add_read(request, shape, IC_READ_KIND_COMMITTED, &op);
memcpy(ic_request_key_row(request, op, &len), &key, sizeof key);
ret = ic_apid_submitter_execute(submitter, request);
ret = ic_request_blob(request, op, data, &value, &len);
```

**Synchronously** the values are in a holder made for the record, lent
to the call and given back: `read_committed_blobs` and
`write_key_blobs` (`ic_apid_conn_read_committed_blobs`,
`ic_apid_conn_write_blobs`). `write_key`, whose records name no blob
field, deletes from a table with blob columns all the same.

```rust
let mut values = BlobValues::new(&rec);
values.set_blob(at_doc, &text)?;
key_op::write_key_blobs(
  &mut conn, WriteKind::Write, &key_rec, &key, &rec, &row, &mut values,
)?;
values.clear();
let found = key_op::read_committed_blobs(
  &mut conn, &key_rec, &key, &rec, &mut row, &mut values,
)?;
```

```c
ret = ic_blob_values_create(rec, &values);
ret = ic_blob_values_set(values, doc, text, text_len);
ret = ic_apid_conn_write_blobs(conn, IC_WRITE_KIND_WRITE, key_rec,
                               key_row, key_len, rec, row, row_len,
                               values);
ic_blob_values_clear(values);
ret = ic_apid_conn_read_committed_blobs(conn, key_rec, key_row, key_len,
                                        rec, row, row_len, values,
                                        &found);
```

**Not taken**: a scan, and a row a scan hands over, name no blob field
(`IC_ERROR_NOT_SUPPORTED`), and a delete of a row taken over from a
scan on such a table is refused (`IC_ERROR_DELETE_WITH_BLOBS`, 7153),
as is any delete on a table with a blob column the client cannot use
(`BlobColumn::is_usable`): one of the first version of the layout, a
striped one, one whose parts table is missing, or one on a table
partitioned by the user or with a TTL. Naming such a column is
refused. `read_unique_committed` takes no blob field, and a BLOB query
runs no program.

The `blobs` example writes, reads and deletes a TEXT and a LONGBLOB in
the three ways.

## 9. Callbacks

A query defined with a callback has it called when it completes:
**on the thread that polls, from inside the poll**, with the connection,
the query and the `user_ref` it was defined with.

```rust
fn on_written(conn: &mut ApidConnection, query: QueryId, user_ref: usize) {
  let error = conn.query(query).and_then(|q| q.error());
  // ...
}

let args = WriteKeyArgs {
  kind: WriteKind::Write,
  callback: Some(on_written),
  user_ref: slot,
  ..WriteKeyArgs::default()
};
conn.write_key(query, trans, &args)?;
```

```c
static void on_written(IC_APID_CONNECTION *conn, IC_QUERY_ID query,
                       void *user_ref)
{
  struct slot *s = user_ref;
  int32_t err = ic_apid_query_error(conn, query);
  ...
}

args.callback = on_written;
args.user_ref = slot;
ret = ic_apid_conn_write_key(conn, query, trans, &args);
```

Inside the callback the query is complete, with its error or its row,
and its transaction's state is settled as far as this query decides it:
a single-query transaction that committed is done, and can be closed
there. The callback may read the query's rows, define queries, start,
commit, roll back and close transactions, and send; a poll inside it
does nothing, and a flush inside it only sends. When it returns the
query is idle again, unless the callback defined it anew, which is how
a pipeline keeps itself full.
It must not free the connection.

In Rust a callback is a plain function, `fn(&mut ApidConnection,
QueryId, usize)`, with `user_ref` its only context; state it shares with
the rest of the program lives where a plain function can reach it, as
in the `pipeline` example's statics.

## 10. Errors

### What an error says

An error is a code. 7000 and up are iClaustron's own; small positive
codes are the operating system's; the rest are NDB's, as the data nodes
report them.

| Codes | Whose |
|---|---|
| 1 to about 130 | the operating system's |
| up to 5999, and 20000 to 21999 | NDB's: the data nodes', the C++ NDB API's and the management server's |
| 6000 to 6999 | yours: what a program's checks refuse with (section 6). NDB keeps this range for applications and so does iClaustron |
| 7000 to 7499 | iClaustron's own, raised in the library: `IC_ERROR_*`, 7000 to 7166 so far |
| 7500 to 7599 | iClaustron's too, but given back by a data node: the codes the library puts in a program for the data node to refuse a row with. One so far, 7500 (`IC_NDB_ERROR_CONDITION`), a row that missed its program's condition |

No error of a data node, of the management server or of a MySQL server
is in the 7000s, so a code there is always iClaustron's. (A data node
that stops says why with a number of its own, and two of those are
7200 and 7400; they are in its log, never an operation's error, and
iClaustron uses neither.)

Each error has:

- a **category**: `User` (the request was wrong: no such row, a
  duplicate key), `Internal`, or `External` (a node failure, an
  overload, a timeout, a lost link);
- a **severity**: `Temporary` (the same request may well succeed if
  tried again), `Error` (it will not; something must change), `Stop`
  (the library can no longer be used);
- a **text**: `message()`, `ic_error_message`.

Some refusals say more than their code: `error_data()` on the query or
the transaction (`ic_apid_query_error_data`). For 893, a duplicate in a
unique index, it is the id of the index.

In C every call that can fail returns 0 or the code. In Rust it returns
`Result<_, IcError>`. A query's own error, and a transaction's, are
asked for once it has completed.

### Errors to know

| Code | What happened | Kind |
|---|---|---|
| 626 | no row with that key; or a program's condition did not hold, on an operation that ignores errors | user |
| 630 | a row with that key is there already | user |
| 893 | the row would break a unique index; the error data names it | user |
| 829 | a program appended to a column that is NULL, or wrote bytes that are no value of the column | user |
| 841 | a program appended to a column of a fixed size | user |
| 842 | a program wrote more bytes than the column holds | user |
| 843 | a program appended nothing to a column | user |
| 854 | a program worked out a number that does not fit 64 bits | user |
| 875 | a program read or wrote a part of no bytes, or of an integer column | user |
| 877 | a program named a place that is not in its memory | user |
| 878 | a program compared a register that was NULL | user |
| 886 | a program ran too long on a row and the data node ended it | user |
| 887 | a program divided by 0 | user |
| 891 | a program shifted by a count of bits that is not 0 to 63 | user |
| 6000–6999 | the row missed a check of a program, which refused it with this code of the application's own | user |
| 7500 | a program's condition did not hold, on an operation that aborts on error (`IC_NDB_ERROR_CONDITION`) | user |
| 241, 283, 284, 709, 710, 723 | the table or index changed or went since it was bound | user: bind again |
| 266 | a lock wait timed out, probably a deadlock | temporary |
| 274, 296 | a scan waited too long for a lock; a scan's batch was kept too long | temporary |
| 233, 4006, 899 and others | a node is out of a resource for the moment | temporary |
| 4010, 4025, 4028, 4029, 4031 | a node failure aborted the transaction | temporary |
| 4119 | a node failure lost the reply to a committed read | temporary |
| 4012 | the replies stopped coming; the outcome is unknown | temporary, see below |
| 7135 | the link to a data node was lost; the node may be up | temporary |
| 7142 | no data node is started | temporary |
| 7159 | an executor's list of requests is full (`submit` only) | temporary |
| 7160 | the executor has stopped | error |
| 7127 | something the library does not do (yet), such as a program on an insert | error |
| 7130, 7164, 7165 | a program needs more than eight registers at once, or is too long; compares different types; names what it does not have | error |
| 7163 | a range of an index scan that cannot be sent | error |
| 7166 | the table has no AUTO_INCREMENT column | error |
| 7139 | too many connections in this process | error |
| 7153, 7155 | a delete that would leave a row's blob parts behind; an indexed column updated through the index | error |
| 7154 | the index is not online | error |
| 7077, 7156 | the row or the key is larger than RonDB allows | error |
| 7129 | a panic inside the library; the connection is unusable | stop |
| 7005 | no memory for what was asked for, as a blob buffer of a length given | stop |

### When to try again

**A temporary error ends the transaction.** Trying again means a new
transaction from the start, every query in it again, preferably after a
short pause that grows with each attempt; the `retry` example does
this. Locks and deadlocks, overloads and node failures all clear up
with time.

**An unknown outcome needs care.** 4012, and the other errors of NDB's
unknown-result class (4008, 4009, 4035), mean the library stopped
hearing about the transaction: it may have committed, or not. They
count as temporary, but before a write is tried again the program has
to know which it was, for instance by reading the row; or the write must
be one that does no harm done twice, such as `Write` with the same
values. A read may simply be tried again.

**A user error does not clear up by itself**: the request has to
change, or the condition is the answer (626 means there is no row).

## 11. Node failure

The library keeps the API node in the cluster on its own: it exchanges
heartbeats with every data node, notices a link that goes quiet,
reconnects with backoff, and after losing every link asks the
management server for its node id again. A program does not restart
anything.

When a data node fails, what the program sees depends on what it had
there:

- **A transaction whose coordinator failed** waits while another data
  node takes over. The new coordinator finishes what can be finished:
  a transaction that had committed is reported committed, one it
  aborts ends with a node-failure error (4010, 4031), temporary. A
  rollback that was asked for ends rolled back.
- **A link lost with no failure reported** ends the transactions that
  used it at once, their outcome unknown to us; the data node aborts
  what an API node it lost had open.
- **A read** whose replica failed ends with 4119 or a node-failure
  error, and can be tried again.
- **New transactions** go to the nodes still started; a hint that names
  a failed node's partition chooses a replica that is up.

In short: retry temporary errors, and treat 4012 as above. A
transaction that goes to a cluster with no started node fails with
7142 until one is back.

## 12. Performance

- **Batch.** One send per data node carries every query defined since
  the last; many queries per transaction, and many transactions in
  flight, cost few round trips.
- **Keep queries.** Make a query once and define it again for each use:
  its rows and buffers are made with it and used again.
- **Hint.** A transaction started by its key's hint runs its first
  query on the node that holds the row.
- **Use committed reads** where no lock is needed: they take none.
- **Work where the rows are.** A scan with a program sends only the
  rows that pass it; a conditional update checks and writes in one
  round trip, and an update that adds to a column needs no read first.
- **AUTO_INCREMENT**: each refill is a round trip, under the table's
  lock, so a table inserted into fast wants a larger prefetch, and an
  insert of many rows a block.
- **Threads.** A connection per thread scales with cores; more receive
  threads help when many threads together read a lot.
- **Many threads, blocking calls:** an executor gathers their calls
  into shared sends. Its own thread wakes every caller, which is what
  limits one executor; a second helps while there are cores for it. A
  blocking call still costs a sleep and a wake-up; keep many calls in
  flight on one thread where the work allows it.
- **Measure release builds.** The library's checks in a debug build
  cost time a release build does not spend.

## 13. What is not done yet

- Programs (section 6) have at most eight registers at once, and no
  subroutines; none runs on an insert, on a write through a unique
  index, on a row with blob values, or on a row a scan hands over.
- Inserts do not fill an AUTO_INCREMENT column by themselves: the
  application asks for the value (section 7).
- Rows a scan has locked are taken over on a connection only, not
  through an executor.
- Blob columns are read and written whole, and by key only: a scan,
  and a row a scan hands over, take no blob field, and no part of a
  value is read or written alone (section 8). Only the second version
  of the blob layout, the one MySQL servers have made since 5.1, is
  read.
- No schema changes: tables and indexes are made through a MySQL
  server.
- No TLS between the API node and the cluster, and no choosing data
  nodes by location domain.
- At most 4 711 connections per process, RonDB's limit for an API
  node.
- Keys in three collations whose keys cannot be placed from their
  weights, `latin2_czech_cs`, `cp1250_czech_cs` and `tis620_thai_ci`,
  are not hinted: such a transaction goes to the next node in turn,
  which works and costs a hop. An ordered run over an index with such a
  column is refused.
- No events, no pushdown joins, no aggregation on the data nodes.
- Linux on x86_64 and aarch64 and macOS on aarch64; no Windows.

# 10 — Open questions

## Decided (2026-09-18)

| Topic | Decision |
|---|---|
| RonDB versions | 26.10 only; no gating for older versions |
| Scope | API node only: read configuration from the management server, never write it; no cluster server, manager, client, process controller, bootstrap, configurator, file server, replication server |
| Name | iClaustron |
| License | MIT |
| Row binding | records over C structs, of the kind the reference API also uses (chapter 04); the 64-bit slot array is not implemented |
| Savepoints | removed from the API |
| Threading | dedicated receive threads that only receive and route; user threads execute signals; user threads never receive |
| 0.1 scope | key lookups (read all lock modes, insert, update, delete, write; unique keys) with commit/rollback, node failure protocols, dictionary, C ABI; scans, pushdown joins and the rest later. Revised 2026-10-08: the interpreter is no longer in 0.1 (see below) |
| Errors | NDB codes and classification kept, our own message texts |
| Hash table | `std::collections::HashMap` |
| Windows | not supported |
| Parsers | no bison; nothing in scope needs a parser generator |
| Tests | designed for the developer to run with `cargo test` and an env var for the cluster |
| Interpreter | the full RonDB 26.10 interpreter may be targeted; revised 2026-10-08: a basic interpreter in 0.3, after scans, the rest later |
| Option parsing | our own table-driven parser |
| Repository | this repository, branch `RUST-iclaustron`, renamed `trunk` for development on 2026-11-05, with each release on a branch of its own (`1.0.0`); **all** existing C code moves unchanged to `legacy-c/` as reference, and is removed from `trunk` and `1.0.0` before release 1.0 (2026-11-05), the C code staying on branch `main`; the Rust workspace takes the root; root `LICENSE` becomes MIT |
| BLOBs | skipped for the moment; tables with BLOB columns can be bound, the BLOB columns themselves cannot be read or written (`IC_ERROR_NOT_SUPPORTED`); 2026-10-08: deletes on such tables are refused too, since the parts would be left behind; BLOBs are phase 10; later, after the first version, since 2026-10-20 |
| Receive threads | count fixed at connect (`GlobalOptions.receive_threads`) |
| Error texts | progressive: codes and classification first, texts added over time, fallback `"NDB error <code>"` |
| Interpreter spill | decision deferred; 0.1 compiles register-only programs and returns `IC_ERROR_CONDITION_TOO_COMPLEX` when more than 8 values are live |

## Decided (2026-10-08)

| Topic | Decision |
|---|---|
| Names | nothing is taken from RonDB, names included; whatever travels on the wire stays identical. Signals, blocks, configuration parameters, fields, keys and modules get names of our own (new stems; `_REQ`/`_CONF`/`_REF`/`_REP`, and `_ORD` or `_REP` where there would be no suffix). RonDB names appear nowhere in code or docs; chapter 05 refers to signals by number and cites no RonDB file and line (chapter 09) |
| Order of work | phase 6: our own names, then tables with BLOB columns, the 4012 timeout, unique keys, every row size; phase 7: C API, documentation, examples in Rust and C, release 0.1; phase 8: the executor, scans and latin1 (moved from phase 6 the same day); phase 9: basic interpreter and AUTO_INCREMENT (chapter 06) |
| Character sets | needed for hashing keys and for merging ordered scans. Revised the same day: encodings, weights and orderings are retrieved from the data nodes through a dictionary request RonDB 26.04 main adds in a separate task, and kept in the global dictionary (chapter 06 §8.6); public standards may be compiled in. latin1 is tested first; until a character set is described, its keys are placed round robin |
| Protocol method | protocols are developed mainly by listening to the network, read with a Wireshark dissector of our own (chapter 06 §6.7); the author answers what the wire does not show; the RonDB source is read only to settle the rest (chapter 09) |
| Wireshark dissector (was Q14) | not in this repository: written in C in a Wireshark source tree of its own, under Wireshark's licence, built with Wireshark (chapter 06 §6.7) |
| Collation weights (was Q15) | `COLLATION_DESC_REQ` (984–986) with the weights flag returns every character's and every contraction's weight string, in as many round trips as the collation needs (chapter 05 §8.2); RonDB 26.04 main, the author's task, 2026-10-08 |
| Scans | synchronous and asynchronous, and fitting the executor model; the executor is built first in phase 8 |
| TLS (was Q8) | not in phases 6–9 |
| Location domains | not in phases 6–9 |
| C++ header, other language bindings | moved from phase 7 to phase 10; later, after the first version, since 2026-10-20 |
| AUTO_INCREMENT | phase 9, with tables without a primary key, after the interpreter and scans it uses |

## Decided (2026-10-09)

| Topic | Decision |
|---|---|
| `LIST_OBJECTS_CONF` (was Q17) | Answered by the author: two words of its own, then the fragment trailer even when sent whole (none, a fragment id, or the number of each carried section and a fragment id: 2 to 5 words, 0 to 2 sections); a long answer goes in 240-word pieces with the fragment bits set, which `ic_apid::fragments` joins. Nothing to change in the client (chapter 05 §2.1). |

## Decided (2026-10-12)

| Topic | Decision |
|---|---|
| The hash of a key in a no-pad collation (was Q16) | Described by the author and seen live: 64-bit FNV-1a over the collation's 16-bit weights, level by level with a zero weight between levels and zero weights within a level skipped, the first three levels always and a fourth only where the string has a weight there; utf8mb4_0900_bin folds its bytes. The result's eight bytes are the column's part of the hashed key (chapter 05 §6.3). Every collation in the `charset` group places keys as the data nodes do; the neighbour-weighted ones are placed in turn. |

## Decided (2026-10-14), applied as recommended at the start of phase 7

| Topic | Decision |
|---|---|
| Multi-cluster (was Q3) | one cluster per `ApidGlobal`; several globals for several clusters; no `cluster_id` parameter in the C ABI (chapter 04) |
| Joinable transactions (was Q4) | dropped; a transaction belongs to the connection that started it |
| Platforms for 0.1 (was Q7) | Linux on x86_64 and aarch64, macOS on aarch64 |
| `nodeid=` and `bind-address=` (was Q9) | both in the connectstring: the node id asked of the management server, the local address every socket binds to before it connects |
| Rows in the C API (was Q10) | the query owns its rows; C gets pointers to them, valid until the query is freed (`ic_apid_query_key_row`, `ic_apid_query_attr_row`); no copy, nothing pointing into the caller's memory |

## Decided (2026-10-20)

| Topic | Decision |
|---|---|
| AUTO_INCREMENT prefetch (was Q13) | 4096 values a refill by default (`GlobalOptions::auto_increment_prefetch`), a size per table beside it, and blocks of consecutive values per call (chapter 04, "AUTO_INCREMENT") |

## Decided (2026-10-22), settled in fact in phase 11

| Topic | Decision |
|---|---|
| Socket auth (was Q2) | only the TLS-capable line goes, `ndbd TLS disabled` and an empty line, with `ok` and `Cleartext ok` taken and `TLS required` refused (`ic_apid::handshake`); every 26.10 cluster since phase 3 has accepted it. No fallback to the legacy `ndbd` / `ndbd passwd` was written, so whether a 26.10 data node still takes it does not matter to us (chapter 05 §1.1) |
| Version announced (was Q5) | RonDB 26.10.0, `0x1A0A00`, in both the NDB and the MySQL version words, in `get nodeid` and `HEARTBEAT_REQ` (`IC_NDB_VERSION`, `IC_MYSQL_VERSION`); every 26.10 cluster since phase 3 has accepted it (chapter 05 §4) |
| Signal and block names (was Q11) | the names of chapter 06 §6.1 stand: applied on 2026-10-09 and unchanged since, through the author's two reviews (chapter 06 §11.1, §11.2). A change the author makes later is one more rename, which, like the first, leaves the wire as it was |
| Writes through a unique index (was Q12) | as recommended, since phase 6.5 (chapter 06 §6.5, item 8): an update through an index whose attribute record holds an indexed column is refused with `IC_ERROR_INDEXED_COLUMN_UPDATE`, since the row is found by those columns, and an insert or a write through an index with `IC_ERROR_NOT_SUPPORTED`; the integration test `uk_refusals_before_sending` checks all three |

## Decided (2026-10-23)

| Topic | Decision |
|---|---|
| Stale ids | a stale id is never followed: ids are 64 bits, a 24-bit slot index and a 40-bit generation, and a slot whose generation would wrap is retired; each scan batch has an id of its own, so one handed back names nothing. The C ABI changed with it (`IC_QUERY_ID`, `IC_TRANS_ID`, `IC_SCAN_ID` to `uint64_t`, `IC_NO_TRANS` 0, `ic_apid_scan_batch_scan(conn, batch)`), and programs built against the earlier header are to be built again; the wire is unchanged (chapter 04, "Ids") |

## Decided (2026-11-11), for phase 12

| Topic | Decision |
|---|---|
| BLOB, TEXT and JSON | move from Later to phase 12: read and written whole, by key, on a connection, through an executor and with the synchronous helpers; the second blob layout only (chapter 06, phase 12) |
| Part writes | in the second round, with the deletes, never beside the main row in the first, so that every operation locks the main row before its parts |
| Part reads | a simple read, the lock taken and let go of in the read: the main row's lock does not fully protect the parts |
| The commit | rides on the last round |
| Committed reads | the main row read committed first, one round when the value is inline; three with parts. A flag on the query, `blob_lock_first`, locks first: two rounds always |
| Round size | at most 1 MiB of part data per BLOB query in a round (`GlobalOptions::blob_round_bytes`) |
| Unique keys | the primary key read through the index first, with the operation's lock, then as by primary key |
| Inserts that ignore errors (was Q14) | an insert has a flag for it, its abort option, which by default does not ignore them: one round. One that ignores them sends the main insert alone in round 1, and its parts with the commit in round 2 only if the row went in |
| The API's shape | ours to choose: each value belongs to its query, a blob field takes no room in a row, the executor swaps buffers, new synchronous helpers; the C ABI only grows (chapter 06, phase 12, "The API") |

## Decided (2026-11-12)

| Topic | Decision |
|---|---|
| Released branches | take no further changes, fixes included: `1.0.0` stays as released, work goes on in `trunk`, and the branch `1.1.0` was made from it on 2026-11-13, blob handling ready to release, for release 1.1.0, and `1.1.1` on 2026-11-16 for the fixes to it (`doc/releasing.md`) |
| How a part is written | always with the write operation (type 4), an insert's parts too, as the reference does, seen on the wire the same day: it costs what an insert costs, and an orphan part left by a write racing an insert is written over, where inserting it would fail with 630 and roll the transaction back (chapter 06, phase 12) |
| The longest blob value (was Q15) | the MySQL type's limit, not only the column's: a value longer than the column's MySQL type holds is refused, as one too long for a column without parts is (4266). Asked after a TINYBLOB of 256 bytes, which its column takes and the data node keeps, was read by a MySQL server as its first 255 (12.3). MySQL's types hold 255 bytes (TINY), 65 535 (TEXT, BLOB), 16 MiB less a byte (MEDIUM) and 4 GiB less a byte (LONG) |
| A column's MySQL type | told by its sizes, as a MySQL server gives each type its own: 256 inline bytes and no parts for the TINY types, parts of 2 000 for TEXT and BLOB, of 4 000 for the MEDIUM types; a column with other sizes, LONG and JSON among them and any whose sizes a column comment changed, counts as LONG (4 GiB less a byte). Chosen by the author over reading MySQL's own description of the table (key 30), whose layout is not yet known |
| A committed BLOB read | tries the main row read committed only when it is its transaction's only operation; if the value then has parts, it is read again with the locking reads, a new transaction at the data nodes, under the same transaction object (the author). The commit is held back from the first round, so that the retry is always possible; a commit after only that read ends at the client. A committed BLOB read in a transaction with other rows always takes the lock first (the author). A committed read leaves no state at the coordinator once run (chapter 05 §6.10) |
| A write that finds no row (was Q16) | deletes only the parts the old head tells of, none here, by default: a committing write takes two rounds whether its row was there or not (the author). An insert of the row racing the write, between its head read, which locks no missing row, and its write, may then leave parts past the value's length, never read. A query flag, `set_blob_probe`, has such a write also delete, if there, the part past its new value's last, and the next while one is; its commit then waits for the answer, a round later |

## Decided (2026-12-11)

| Topic | Decision |
|---|---|
| An application's refusal codes (was Q18) | (changed on 2026-12-16, below: 6000 to 6999, the library's code 7500.) 6001 to 6999. 6000 stays the library's, for a missed condition, as built in phase 11.5; a program brought over from the reference API renumbers its 6000 |
| The two memory instructions that stop a data node (was Q23) | offered, as the reference API offers them, with the warning in the user guide: `append_column_from_memory` of more than the column has room for, and `write_column_part` into a NULL column (phase 11.12). The data node is to be fixed in a task of its own |
| A check in a scan's program (was Q19) | no, as built: a scan refuses a program with checks (`IC_ERROR_NOT_SUPPORTED`), since the data node would end the whole scan on such a code where a row was meant to be passed over. A scan that is to stop at a row has `stop_after` and `accept_last` (phase 11.15), which end a fragment without a code. To be opened if an application wants a scan ended with a code of its own |
| A check that refuses where its condition is true (was Q20) | `refuse_if(cond, code)` beside `refuse_unless`, and `ic_program_refuse_if` in C: a row whose condition is unknown, from a NULL, passes it |
| A program that can run past what the data node runs on a row (was Q21) | left to the data node, as built: the finish limits a program's words and terms, not what runs, and the operation fails with 886. With loops no count of the longest path can be made, and a count without them refuses programs whose rows never take it |

## Decided (2026-12-16)

| Topic | Decision |
|---|---|
| The names and the shape of the new program API (was Q22) | as built, seen by the reviewer of the pull request that brought it: the `InstructionBuilder` beside the `ProgramBuilder`, registers by number, `label`/`place`/`jump`, and the names of phases 11.5 to 11.12 (`refuse_unless`, `refuse_with`, `bit_and`, `multiply`, `like`, `jump_if_column`, the memory methods and the rest) |
| The library's codes and the application's | iClaustron's codes are the 7000s, which no error of RonDB's or of MySQL's is in: 7000 to 7499 for what the library raises itself, never 7200 or 7400, which are a data node's reasons to stop; 7500 to 7599 for what it has a data node refuse a row with. The missed condition moves from 6000 to 7500, the first of that block, and 6000 to 6999 is the application's, whole, as the reference has it (chapter 05 §10, chapter 06 11.19) |
| Programs through a unique index | a read, an update and a delete through a unique index take a program and reads after, as the reference's do (chapter 06, 11.18); a write through an index stays refused, as the reference refuses it. A program may assign an indexed column, which the data node keeps in the index; an update's own value for one stays refused (Q12) |

## Still open

The recommendation is the default and the plan proceeds on it unless
you object.

| # | Question | Recommendation / how to resolve |
|---|---|---|
| Q6 | Which non-C/C++ languages get a smoke-test binding (later since 2026-10-20; phase 10 from 2026-10-08, phase 7 before)? | Suggest Python (`ctypes`) and Java (Panama) as the two that matter to RonDB users; Go and Node if cheap. |

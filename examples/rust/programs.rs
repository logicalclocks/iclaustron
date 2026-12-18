// Copyright (c) 2026 Hopsworks and/or its affiliates.
// Licensed under the MIT License. See LICENSE in the repository root.

//! programs: a tour of what a program run in the data nodes can do
//! (doc/user-guide.md, section 6), one exercise for each, to read,
//! run and change.
//!
//! 1. Checks: `refuse_unless` and `refuse_if`, with codes of the
//!    application's own, and how the two differ for a NULL.
//! 2. Values and outputs: arithmetic and bitwise values worked out on
//!    the row and given back by a read, without the columns travelling.
//! 3. Patterns: `like` and `not_like` as a scan's filter.
//! 4. A scan with outputs, and `stop_after`, which ends each fragment
//!    at its first row.
//! 5. A program on a write: a counter that starts on the row the write
//!    inserts, with `inserts()` and `program_on_insert`.
//! 6. Instructions: a loop, a column compared where it lies, and a
//!    column read into the program's memory.
//! 7. Through a unique index: an update and a delete of the row found
//!    by its unique key, each with a program.
//!
//! Each exercise is a function of its own, and `run` calls them in
//! order; comment out the ones you are not working on. It works on
//! `ic_ex.t1` (`examples/setup.sql`), on rows 400 to 409 and 420,
//! which no other example writes.
//!
//! ```text
//! cargo run -p ic_examples --example programs -- [connectstring]
//! ```

use std::sync::Arc;

use ic_apid::apid_conn::ApidConnection;
use ic_apid::instructions::InstructionBuilder;
use ic_apid::instructions::MemoryWidth;
use ic_apid::key_op;
use ic_apid::program::Cmp;
use ic_apid::program::Program;
use ic_apid::program::ProgramBuilder;
use ic_apid::query::ApidQuery;
use ic_apid::query::QueryId;
use ic_apid::query::ReadKeyArgs;
use ic_apid::query::WriteKeyArgs;
use ic_apid::query::WriteKind;
use ic_apid::record::Record;
use ic_apid::scan::ScanArgs;
use ic_apid::transaction::CommitState;
use ic_apid::transaction::TransactionHint;
use ic_examples::check;
use ic_examples::connect;
use ic_examples::exit_on;
use ic_examples::finish;
use ic_examples::get_i32;
use ic_examples::get_u32;
use ic_examples::get_varchar;
use ic_examples::put_u32;
use ic_examples::put_varchar;
use ic_examples::Values;
use ic_examples::EX_DB;
use ic_examples::EX_INDEX;
use ic_examples::EX_TABLE;
use ic_examples::T1;
use ic_port::err;
use ic_port::IcError;
use ic_signals::interp::IC_REFUSE_CONDITION;
use ic_signals::key_ops;

/// This example's rows: ids from here up, code the same as id.
///
/// | id  | val  | name      |
/// |-----|------|-----------|
/// | 400 | 0    | 'apple 0' |
/// | 401 | 10   | 'pear 1'  |
/// | 402 | 20   | 'apple 2' |
/// | ... | ...  | ...       |
/// | 407 | 70   | 'pear 7'  |
/// | 408 | 80   | NULL      |
/// | 409 | NULL | 'pear 9'  |
const EX_FIRST: u32 = 400;
/// How many rows it writes.
const EX_ROWS: u32 = 10;
/// The row whose name is NULL.
const EX_NO_NAME: u32 = EX_FIRST + 8;
/// The row whose val is NULL.
const EX_NO_VAL: u32 = EX_FIRST + 9;
/// The row exercise 5 deletes and writes.
const EX_COUNTER: u32 = 420;

// Codes of this example's own. An application's are 6000 to 6999.
/// The row's code is not the caller's.
const EX_NOT_OURS: u32 = 6001;
/// val is less than the amount to take.
const EX_TOO_LITTLE: u32 = 6002;
/// `refuse_if(val < 5)` met.
const EX_BELOW_FIVE: u32 = 6003;
/// `refuse_unless(val >= 5)` missed.
const EX_NOT_FIVE: u32 = 6004;
/// The instructions found the name they refuse.
const EX_THAT_NAME: u32 = 6010;
/// The instructions found no name.
const EX_NAMELESS: u32 = 6011;

/// What a query is run as, by [`run_query`].
#[derive(Clone, Copy)]
enum Op {
  /// A read by primary key into the query's attribute row.
  Read,
  /// An update of the row, which must be there.
  Update,
  /// A delete of the row, which must be there.
  Delete,
  /// A write: an update of the row if it is there, else an insert.
  /// `on_insert` runs the program on an inserted row too.
  Write { on_insert: bool },
}

/// Write this example's rows, over whatever an earlier run left.
fn write_rows(conn: &mut ApidConnection, t1: &T1) -> Result<(), IcError> {
  let mut row = t1.row();
  let mut place: u32 = 0;
  while place < EX_ROWS {
    let id = EX_FIRST + place;
    let fruit = if place % 2 == 1 { "pear" } else { "apple" };
    let name = format!("{} {}", fruit, place);
    let values = Values {
      id,
      val: if id == EX_NO_VAL {
        None
      } else {
        Some((place * 10) as i32)
      },
      code: id,
      name: if id == EX_NO_NAME {
        None
      } else {
        Some(name.as_str())
      },
    };
    row.fill(0);
    t1.fill(&t1.rec, &mut row, &values)?;
    key_op::write_key(
      conn,
      key_ops::IC_OP_WRITE,
      &t1.rec,
      &row,
      &t1.rec,
      &row,
    )?;
    place += 1;
  }
  Ok(())
}

/// The query, to set its program, inputs and rows.
fn query_of(
  conn: &mut ApidConnection,
  query: QueryId,
) -> Result<&mut ApidQuery, IcError> {
  match conn.query_mut(query) {
    Some(query) => Ok(query),
    None => Err(IcError::new(err::IC_ERROR_NO_SUCH_FIELD)),
  }
}

/// Run `query` as `op` says, as a transaction of its own, and wait:
/// `None` if it committed, else the code of the error it ended with,
/// the query's or the transaction's. The query is taken back from the
/// executed list, and keeps its results until its next use.
fn run_query(
  conn: &mut ApidConnection,
  t1: &T1,
  query: QueryId,
  op: Op,
) -> Result<Option<u32>, IcError> {
  let trans = conn.start_transaction(TransactionHint::Any, Some(&t1.table))?;
  match op {
    Op::Read => conn.read_key(query, trans, &ReadKeyArgs::default())?,
    Op::Update => {
      let args = WriteKeyArgs {
        kind: WriteKind::Update,
        ..WriteKeyArgs::default()
      };
      conn.write_key(query, trans, &args)?;
    }
    Op::Delete => {
      let args = WriteKeyArgs {
        kind: WriteKind::Delete,
        ..WriteKeyArgs::default()
      };
      conn.write_key(query, trans, &args)?;
    }
    Op::Write { on_insert } => {
      let args = WriteKeyArgs {
        kind: WriteKind::Write,
        program_on_insert: on_insert,
        ..WriteKeyArgs::default()
      };
      conn.write_key(query, trans, &args)?;
    }
  }
  conn.commit_transaction(trans)?;
  let (state, trans_error) = finish(conn, trans)?;
  let query_error = conn.query(query).and_then(|done| done.error());
  while conn.get_next_executed_query().is_some() {}
  if state == CommitState::Committed && query_error.is_none() {
    return Ok(None);
  }
  match query_error.or(trans_error) {
    Some(e) => Ok(Some(e.code as u32)),
    None => Ok(Some(err::IC_ERROR_TRANSACTION_ROLLED_BACK as u32)),
  }
}

/// Read row `id` with no program: its val and its name.
fn val_and_name(
  conn: &mut ApidConnection,
  t1: &T1,
  id: u32,
) -> Result<(Option<i32>, Option<String>), IcError> {
  let mut key = t1.row();
  put_u32(&t1.rec, &mut key, t1.id, id)?;
  let mut row = t1.row();
  let found = key_op::read_committed(conn, &t1.rec, &key, &t1.rec, &mut row)?;
  check(found, "the row is there")?;
  Ok((
    get_i32(&t1.rec, &row, t1.val),
    get_varchar(&t1.rec, &row, t1.name),
  ))
}

/// A condition for a scan: the row is one of this example's ten.
fn ours(b: &mut ProgramBuilder, t1: &T1) -> ic_apid::program::Cond {
  let id = b.column(t1.id);
  let first = b.integer(i64::from(EX_FIRST));
  let low = b.compare(Cmp::Ge, id, first);
  let end = b.integer(i64::from(EX_FIRST + EX_ROWS));
  let high = b.compare(Cmp::Lt, id, end);
  b.and(low, high)
}

/// Run a table scan with `program` and give the ids it returns, in
/// order, each with output 0 for its row if the program writes it.
fn scan_ids(
  conn: &mut ApidConnection,
  t1: &T1,
  program: &Arc<Program>,
) -> Result<Vec<(u32, Option<i64>)>, IcError> {
  let scan = conn.create_scan(&t1.table, &t1.rec)?;
  conn.set_scan_program(scan, Some(program))?;
  conn.start_scan(scan, &ScanArgs::default())?;
  let mut rows: Vec<(u32, Option<i64>)> = Vec::new();
  while conn.next_row(scan)? {
    let id = get_u32(&t1.rec, conn.scan_row(scan), t1.id).unwrap_or(0);
    rows.push((id, conn.scan_output(scan, 0)));
  }
  if let Some(e) = conn.scan(scan).and_then(|done| done.error()) {
    return Err(e);
  }
  conn.free_scan(scan)?;
  rows.sort_unstable();
  Ok(rows)
}

/// The ids alone of what [`scan_ids`] gave.
fn ids_of(rows: &[(u32, Option<i64>)]) -> Vec<u32> {
  let mut ids: Vec<u32> = Vec::new();
  for (id, _) in rows {
    ids.push(*id);
  }
  ids
}

/// Exercise 1. Checks.
///
/// A program's one condition says only that the row missed
/// it (7500). A check has a code of your own, a program may have
/// several, and the operation fails with the code of the first one its
/// row does not get past.
fn checks(
  conn: &mut ApidConnection,
  t1: &T1,
  id_rec: &Record,
  name_rec: &Record,
) -> Result<(), IcError> {
  println!("1. Checks");
  // Take input 1 from val: refused with 6001 unless code is input 0,
  // and with 6002 if val is below input 1.
  let mut b = ProgramBuilder::new(&t1.table);
  let code = b.column(t1.code);
  let caller = b.input(0);
  let is_ours = b.compare(Cmp::Eq, code, caller);
  b.refuse_unless(is_ours, EX_NOT_OURS);
  let val = b.column(t1.val);
  let amount = b.input(1);
  let short = b.compare(Cmp::Lt, val, amount);
  b.refuse_if(short, EX_TOO_LITTLE);
  let left = b.subtract(val, amount);
  b.assign(t1.val, left);
  let take = b.finish(None)?;

  // Row 402: code 402, val 20. The attribute row holds the key alone,
  // which leaves val to the program.
  let row_id = EX_FIRST + 2;
  let query = conn.create_query(&t1.table, id_rec, id_rec)?;
  let q = query_of(conn, query)?;
  q.set_program(Some(&take))?;
  put_u32(id_rec, q.key_row_mut(), t1.id, row_id)?;
  put_u32(id_rec, q.attr_row_mut(), t1.id, row_id)?;
  for (caller, amount, expected) in [
    (999, 5, Some(EX_NOT_OURS)),
    (i64::from(row_id), 50, Some(EX_TOO_LITTLE)),
    (i64::from(row_id), 5, None),
  ] {
    let q = query_of(conn, query)?;
    q.set_input(0, caller)?;
    q.set_input(1, amount)?;
    let ended = run_query(conn, t1, query, Op::Update)?;
    println!("   take {} as {}: {:?}", amount, caller, ended);
    check(ended == expected, "6001, then 6002, then committed")?;
  }
  let (val, _) = val_and_name(conn, t1, row_id)?;
  check(val == Some(15), "only the third update took 5 from 20")?;
  conn.free_query(query)?;

  // The two kinds differ for a NULL. Row 409 has val NULL, so neither
  // "val < 5" nor "val >= 5" is known to be true there.
  let mut b = ProgramBuilder::new(&t1.table);
  let val = b.column(t1.val);
  let five = b.integer(5);
  let below = b.compare(Cmp::Lt, val, five);
  b.refuse_if(below, EX_BELOW_FIVE);
  let lenient = b.finish(None)?;

  let mut b = ProgramBuilder::new(&t1.table);
  let val = b.column(t1.val);
  let five = b.integer(5);
  let enough = b.compare(Cmp::Ge, val, five);
  b.refuse_unless(enough, EX_NOT_FIVE);
  let strict = b.finish(None)?;

  // An update of the name, the new value in the attribute row.
  let query = conn.create_query(&t1.table, id_rec, name_rec)?;
  for (program, name, expected) in [
    (&lenient, "lenient", None),
    (&strict, "strict", Some(EX_NOT_FIVE)),
  ] {
    let q = query_of(conn, query)?;
    q.set_program(Some(program))?;
    put_u32(id_rec, q.key_row_mut(), t1.id, EX_NO_VAL)?;
    put_varchar(name_rec, q.attr_row_mut(), t1.name, Some(name))?;
    let ended = run_query(conn, t1, query, Op::Update)?;
    println!("   val NULL, the {} check: {:?}", name, ended);
    check(
      ended == expected,
      "refuse_if passes a NULL, refuse_unless not",
    )?;
  }
  let (_, name) = val_and_name(conn, t1, EX_NO_VAL)?;
  check(
    name.as_deref() == Some("lenient"),
    "the first one renamed it",
  )?;
  conn.free_query(query)
}

/// Exercise 2. Values and outputs.
///
/// Arithmetic and bitwise values are worked out
/// by the data node, and an output gives a number back to the
/// operation: here a read that asks for no column at all but the key.
fn values_and_outputs(
  conn: &mut ApidConnection,
  t1: &T1,
  id_rec: &Record,
) -> Result<(), IcError> {
  println!("2. Values and outputs");
  let mut b = ProgramBuilder::new(&t1.table);
  // Output 0 = (val * 3 + 1) / 2, a division of integers.
  let val = b.column(t1.val);
  let three = b.integer(3);
  let thrice = b.multiply(val, three);
  let one = b.integer(1);
  let more = b.add(thrice, one);
  let two = b.integer(2);
  let half = b.divide(more, two);
  b.output(0, half);
  // Output 1 = id modulo input 0.
  let id = b.column(t1.id);
  let by = b.input(0);
  let over = b.remainder(id, by);
  b.output(1, over);
  // Output 2 = (id AND 15) shifted left by 2.
  let fifteen = b.integer(15);
  let low_bits = b.bit_and(id, fifteen);
  let shifted = b.shift_left(low_bits, two);
  b.output(2, shifted);
  // Output 3 = val XOR 255.
  let all = b.integer(255);
  let flipped = b.bit_xor(val, all);
  b.output(3, flipped);
  let program = b.finish(None)?;

  // Row 403: val 30.
  let row_id = EX_FIRST + 3;
  let query = conn.create_query(&t1.table, id_rec, id_rec)?;
  let q = query_of(conn, query)?;
  q.set_program(Some(&program))?;
  q.set_input(0, 7)?;
  put_u32(id_rec, q.key_row_mut(), t1.id, row_id)?;
  let ended = run_query(conn, t1, query, Op::Read)?;
  check(ended.is_none(), "the read succeeds")?;
  let mut outputs: Vec<Option<i64>> = Vec::new();
  if let Some(done) = conn.query(query) {
    for n in 0..5 {
      outputs.push(done.output(n));
    }
  }
  println!("   row 403, outputs 0 to 4: {:?}", outputs);
  check(
    outputs == [Some(45), Some(403 % 7), Some(12), Some(225), None],
    "45, 4, 12 and 225, and none for an output the program has not",
  )?;

  // A NULL is no output: on row 409, whose val is NULL, the program
  // fails with 878. Test with is_null in a condition where it may be.
  put_u32(
    id_rec,
    query_of(conn, query)?.key_row_mut(),
    t1.id,
    EX_NO_VAL,
  )?;
  let ended = run_query(conn, t1, query, Op::Read)?;
  println!("   row 409, val NULL: {:?}", ended);
  check(ended == Some(878), "a NULL output fails with 878")?;
  conn.free_query(query)
}

/// Exercise 3. Patterns.
///
/// `like` is SQL's LIKE, matched in the data node, so the
/// rows that do not match never travel.
fn patterns(conn: &mut ApidConnection, t1: &T1) -> Result<(), IcError> {
  println!("3. Patterns");
  let mut b = ProgramBuilder::new(&t1.table);
  let mine = ours(&mut b, t1);
  let name = b.column(t1.name);
  let pear = b.like(name, b"pear%");
  let both = b.and(mine, pear);
  let pears = b.finish(Some(both))?;

  let mut b = ProgramBuilder::new(&t1.table);
  let mine = ours(&mut b, t1);
  let name = b.column(t1.name);
  let other = b.not_like(name, b"pear%");
  let both = b.and(mine, other);
  let not_pears = b.finish(Some(both))?;

  // '_' is exactly one character: 'apple 2' and no other.
  let mut b = ProgramBuilder::new(&t1.table);
  let mine = ours(&mut b, t1);
  let name = b.column(t1.name);
  let two = b.like(name, b"a____ 2");
  let both = b.and(mine, two);
  let apple_two = b.finish(Some(both))?;

  let found = ids_of(&scan_ids(conn, t1, &pears)?);
  println!("   name LIKE 'pear%': {:?}", found);
  // Exercise 1 renamed row 409 to 'lenient'.
  check(found == [401, 403, 405, 407], "the four pears")?;
  let found = ids_of(&scan_ids(conn, t1, &not_pears)?);
  println!("   name NOT LIKE 'pear%': {:?}", found);
  // Row 408, whose name is NULL, is found by neither.
  check(
    found == [400, 402, 404, 406, 409],
    "the apples and 'lenient', and not the NULL name",
  )?;
  let found = ids_of(&scan_ids(conn, t1, &apple_two)?);
  println!("   name LIKE 'a____ 2': {:?}", found);
  check(found == [402], "row 402 alone")
}

/// Exercise 4. A scan's outputs, and `stop_after`.
///
/// The outputs are read for each row. With `stop_after` the data
/// node reads a fragment no further than the first row that passes the
/// filter and has the stop condition true.
fn scan_outputs_and_stop(
  conn: &mut ApidConnection,
  t1: &T1,
) -> Result<(), IcError> {
  println!("4. A scan's outputs, and stop_after");
  // This example's rows with a val, and output 0 = val * 2. The filter
  // keeps the NULL val out, which would be no output.
  let mut b = ProgramBuilder::new(&t1.table);
  let mine = ours(&mut b, t1);
  let val = b.column(t1.val);
  let has_val = b.is_not_null(val);
  let both = b.and(mine, has_val);
  let two = b.integer(2);
  let twice = b.multiply(val, two);
  b.output(0, twice);
  let doubled = b.finish(Some(both))?;

  let rows = scan_ids(conn, t1, &doubled)?;
  println!("   (id, val * 2): {:?}", rows);
  check(rows.len() == 9, "nine rows have a val")?;
  // Exercise 1 took 5 from row 402's val: it is 15, the others
  // (id - 400) * 10.
  for (id, output) in &rows {
    let val = if *id == 402 {
      15
    } else {
      i64::from(*id - EX_FIRST) * 10
    };
    check(*output == Some(val * 2), "output 0 is twice the row's val")?;
  }

  // The same filter, stopping after any row with val >= 0, which is
  // every row it passes: each fragment gives its first such row and is
  // read no further. It stops a fragment, not the scan, so there are as
  // many rows as fragments holding one of ours.
  let mut b = ProgramBuilder::new(&t1.table);
  let mine = ours(&mut b, t1);
  let val = b.column(t1.val);
  let has_val = b.is_not_null(val);
  let both = b.and(mine, has_val);
  let zero = b.integer(0);
  let any = b.compare(Cmp::Ge, val, zero);
  b.stop_after(any);
  let first_only = b.finish(Some(both))?;
  check(first_only.stops(), "the program says it stops")?;

  let stopped = ids_of(&scan_ids(conn, t1, &first_only)?);
  println!(
    "   stop_after: {} of the 9 rows, one for each fragment: {:?}",
    stopped.len(),
    stopped
  );
  // With every row in a fragment of its own it would be all nine.
  check(
    !stopped.is_empty() && stopped.len() <= 9,
    "no more rows than without it",
  )
}

/// Exercise 5. A program on a write.
///
/// A write updates the row if it is there and
/// inserts it if it is not. With `program_on_insert` the program runs
/// on the inserted row too, and `inserts()` tells it which it is on.
fn program_on_a_write(
  conn: &mut ApidConnection,
  t1: &T1,
  id_rec: &Record,
  val_rec: &Record,
) -> Result<(), IcError> {
  println!("5. A program on a write");
  // A counter that starts at its first step: val = input 0 on a new
  // row, val + input 0 on one that was there. Output 0 says which: 1
  // for a row the write made, 0 for one it found.
  let mut b = ProgramBuilder::new(&t1.table);
  let val = b.column(t1.val);
  let step = b.input(0);
  let sum = b.add(val, step);
  let is_new = b.inserts();
  let was_there = b.not(is_new);
  b.assign_if(t1.val, step, is_new);
  b.assign_if(t1.val, sum, was_there);
  let counter = b.finish(None)?;

  // The write's own row holds the key and code, which is NOT NULL with
  // no default, and leaves val to the program. val is read back after.
  let key_code = t1.record_over(&[t1.id, t1.code])?;
  let query = conn.create_query(&t1.table, id_rec, &key_code)?;
  let q = query_of(conn, query)?;
  q.set_program(Some(&counter))?;
  q.set_reads_after(Some(val_rec))?;
  q.set_input(0, 5)?;
  put_u32(id_rec, q.key_row_mut(), t1.id, EX_COUNTER)?;
  put_u32(&key_code, q.attr_row_mut(), t1.id, EX_COUNTER)?;
  put_u32(&key_code, q.attr_row_mut(), t1.code, EX_COUNTER)?;

  // Without program_on_insert the program is left out where the write
  // inserts: the row is made of the write's values alone, val NULL.
  delete_counter(conn, t1)?;
  let ended = run_query(conn, t1, query, Op::Write { on_insert: false })?;
  check(ended.is_none(), "the write inserts")?;
  let (val, _) = val_and_name(conn, t1, EX_COUNTER)?;
  println!("   no program_on_insert, the row made: val {:?}", val);
  check(val.is_none(), "the program did not run on the insert")?;

  // With it: 5 on the row the first write makes, then 10 and 15 on the
  // row the next two find.
  delete_counter(conn, t1)?;
  for expected in [5, 10, 15] {
    let ended = run_query(conn, t1, query, Op::Write { on_insert: true })?;
    check(ended.is_none(), "the write succeeds")?;
    let after = conn
      .query(query)
      .and_then(|done| get_i32(val_rec, done.after_row(), t1.val));
    println!("   program_on_insert, val read back: {:?}", after);
    check(after == Some(expected), "5, then 10, then 15")?;
  }
  conn.free_query(query)
}

/// Delete exercise 5's row; its absence is no failure.
fn delete_counter(conn: &mut ApidConnection, t1: &T1) -> Result<(), IcError> {
  let mut key = t1.row();
  put_u32(&t1.rec, &mut key, t1.id, EX_COUNTER)?;
  let delete = key_ops::IC_OP_DELETE;
  match key_op::write_key(conn, delete, &t1.rec, &key, &t1.rec, &key) {
    Ok(()) => Ok(()),
    Err(e) if e.code as u32 == key_op::IC_NDB_ERROR_NO_SUCH_ROW => Ok(()),
    Err(e) => Err(e),
  }
}

/// Exercise 6. Instructions.
///
/// What a condition cannot say is written an
/// instruction at a time: eight registers, 0 to 7, labels, and jumps.
/// A jump to a label placed before it is a loop.
fn instructions(
  conn: &mut ApidConnection,
  t1: &T1,
  id_rec: &Record,
  name_rec: &Record,
) -> Result<(), IcError> {
  println!("6. Instructions");
  // The name the program refuses, in a row filled as one to write.
  let mut that_name = vec![0; name_rec.row_size() as usize];
  put_varchar(name_rec, &mut that_name, t1.name, Some("pear 1"))?;

  let mut b = InstructionBuilder::new(&t1.table);
  let (again, done) = (b.label(), b.label());
  let (that, nameless) = (b.label(), b.label());
  // A column compared where it lies, a string that no register holds:
  // refuse the row named 'pear 1' with 6010.
  b.jump_if_column(Cmp::Eq, t1.name, name_rec, &that_name, that);
  // The name read whole into memory at place 0: r4 = how many bytes,
  // NULL for a NULL name, which is refused with 6011. Its bytes stand
  // 4 bytes after the place, the length byte of a VARCHAR first.
  b.set_integer(3, 0);
  b.read_column_to_memory(t1.name, 3, 4);
  b.jump_if_null(4, nameless);
  b.load(MemoryWidth::U8, 5, 4); // r5 = the length byte
  b.load(MemoryWidth::U8, 6, 5); // r6 = the first character

  // A loop: r1 = 1 + 2 + ... + input 0.
  b.read_input(0, 0); // r0 = how far
  b.set_integer(1, 0); // r1 = the sum
  b.set_integer(2, 0); // r2 = the turns done
  b.place(again);
  b.jump_if(Cmp::Ge, 2, 0, done);
  b.add_integer(2, 2, 1);
  b.add(1, 1, 2);
  b.jump(again); // backwards
  b.place(done);
  // Every output on every way through that accepts.
  b.write_output(0, 1);
  b.write_output(1, 5);
  b.write_output(2, 6);
  b.accept();
  b.place(that);
  b.refuse_with(EX_THAT_NAME);
  b.place(nameless);
  b.refuse_with(EX_NAMELESS);
  let program = b.finish()?;

  let query = conn.create_query(&t1.table, id_rec, id_rec)?;
  let q = query_of(conn, query)?;
  q.set_program(Some(&program))?;
  q.set_input(0, 100)?;
  for (row_id, expected) in [
    (EX_FIRST + 4, None),
    (EX_FIRST + 1, Some(EX_THAT_NAME)),
    (EX_NO_NAME, Some(EX_NAMELESS)),
  ] {
    put_u32(id_rec, query_of(conn, query)?.key_row_mut(), t1.id, row_id)?;
    let ended = run_query(conn, t1, query, Op::Read)?;
    check(ended == expected, "accepted, then 6010, then 6011")?;
    match ended {
      Some(code) => println!("   row {}: refused with {}", row_id, code),
      None => {
        let mut outputs: Vec<Option<i64>> = Vec::new();
        if let Some(done) = conn.query(query) {
          for n in 0..3 {
            outputs.push(done.output(n));
          }
        }
        println!("   row {}: the sum to 100, the name's length", row_id);
        println!("   and its first character: {:?}", outputs);
        // 'apple 4' is 7 bytes, and 'a' is 97.
        check(outputs == [Some(5050), Some(7), Some(97)], "5050, 7 and 97")?;
      }
    }
  }
  conn.free_query(query)
}

/// Exercise 7. Through a unique index.
///
/// A read, an update and a delete through a unique index take a
/// program as those by primary key do: the row is found by its unique
/// key, here code, and the program runs on it. A write through an
/// index takes none, with a program or without.
fn through_a_unique_index(
  conn: &mut ApidConnection,
  t1: &T1,
  name_rec: &Record,
  val_rec: &Record,
) -> Result<(), IcError> {
  println!("7. Through a unique index");
  // A MySQL server names the hash index of UNIQUE KEY t1_code
  // t1_code$unique. The key row of a query through it holds code.
  let index = conn.index_bind(EX_DB, EX_INDEX, EX_TABLE)?;
  let code_rec = t1.record_over(&[t1.code])?;

  // val = val - input 0, refused with 6002 if val is below input 0;
  // output 0 is val as it was.
  let mut b = ProgramBuilder::new(&t1.table);
  let val = b.column(t1.val);
  let amount = b.input(0);
  let short = b.compare(Cmp::Lt, val, amount);
  b.refuse_if(short, EX_TOO_LITTLE);
  b.output(0, val);
  let left = b.subtract(val, amount);
  b.assign(t1.val, left);
  let take = b.finish(None)?;

  // The condition val = input 0.
  let mut b = ProgramBuilder::new(&t1.table);
  let val = b.column(t1.val);
  let read = b.input(0);
  let same = b.compare(Cmp::Eq, val, read);
  let unchanged = b.finish(Some(same))?;

  // An update of the row whose code is 405, which has val 50: its name
  // from the attribute row, its val from the program, read back after.
  let query = conn.create_unique_query(&index, &code_rec, name_rec)?;
  let q = query_of(conn, query)?;
  q.set_program(Some(&take))?;
  q.set_reads_after(Some(val_rec))?;
  put_u32(&code_rec, q.key_row_mut(), t1.code, EX_FIRST + 5)?;
  put_varchar(name_rec, q.attr_row_mut(), t1.name, Some("taken"))?;
  for (amount, expected) in [(500, Some(EX_TOO_LITTLE)), (8, None)] {
    query_of(conn, query)?.set_input(0, amount)?;
    let ended = run_query(conn, t1, query, Op::Update)?;
    println!("   by code 405, take {}: {:?}", amount, ended);
    check(ended == expected, "6002, then committed")?;
  }
  let (was, after) = match conn.query(query) {
    Some(done) => (done.output(0), get_i32(val_rec, done.after_row(), t1.val)),
    None => (None, None),
  };
  println!("   val was {:?}, and is {:?}", was, after);
  check(was == Some(50) && after == Some(42), "50 before, 42 after")?;
  let (val, name) = val_and_name(conn, t1, EX_FIRST + 5)?;
  check(
    val == Some(42) && name.as_deref() == Some("taken"),
    "the row has both the program's val and the update's name",
  )?;

  // A delete of the row whose code is 420, exercise 5's, only while its
  // val is still what was read: 15. A missed condition is 7500 where
  // the operation aborts on error, as a delete does unless told not to.
  let q = query_of(conn, query)?;
  q.set_program(Some(&unchanged))?;
  q.set_reads_after(None)?;
  put_u32(&code_rec, q.key_row_mut(), t1.code, EX_COUNTER)?;
  let missed = Some(u32::from(IC_REFUSE_CONDITION));
  for (read, expected) in [(14, missed), (15, None)] {
    query_of(conn, query)?.set_input(0, read)?;
    let ended = run_query(conn, t1, query, Op::Delete)?;
    println!("   by code 420, delete if val is {}: {:?}", read, ended);
    check(ended == expected, "7500, then committed")?;
  }
  let mut key = t1.row();
  put_u32(&t1.rec, &mut key, t1.id, EX_COUNTER)?;
  let mut row = t1.row();
  let found = key_op::read_committed(conn, &t1.rec, &key, &t1.rec, &mut row)?;
  check(!found, "row 420 is gone")?;
  conn.free_query(query)
}

fn run(args: &[String]) -> Result<(), IcError> {
  let (_global, mut conn) = connect(args, "ex_programs")?;
  let t1 = T1::bind(&mut conn)?;
  write_rows(&mut conn, &t1)?;
  let id_rec = t1.record_over(&[t1.id])?;
  let name_rec = t1.record_over(&[t1.name])?;
  let val_rec = t1.record_over(&[t1.val])?;

  // Exercises 3 and 4 count on what 1 left in rows 402 and 409, and 7
  // on the row 5 left.
  checks(&mut conn, &t1, &id_rec, &name_rec)?;
  values_and_outputs(&mut conn, &t1, &id_rec)?;
  patterns(&mut conn, &t1)?;
  scan_outputs_and_stop(&mut conn, &t1)?;
  program_on_a_write(&mut conn, &t1, &id_rec, &val_rec)?;
  instructions(&mut conn, &t1, &id_rec, &name_rec)?;
  through_a_unique_index(&mut conn, &t1, &name_rec, &val_rec)
}

fn main() {
  let args: Vec<String> = std::env::args().collect();
  exit_on(run(&args));
  println!("programs: all checks passed");
}

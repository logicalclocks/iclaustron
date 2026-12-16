// Copyright (c) 2026 Hopsworks and/or its affiliates.
// Licensed under the MIT License. See LICENSE in the repository root.

//! Integration tests of the C ABI against a live RonDB cluster, run by
//! `cargo xtask test-integration` with the `ic_apid` ones. The exported
//! functions are called as a C program calls them: handles, ids, out
//! pointers, codes, and a callback through the trampoline. The cluster
//! and the MySQL client are named by the same variables as there
//! (`IC_TEST_CONNECTSTRING`, `IC_TEST_MYSQL`); a test that lacks one
//! says so and returns.

#![cfg(feature = "integration")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::c_char;
use std::ffi::c_void;
use std::ffi::CStr;
use std::ffi::CString;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;

use iclaustron::*;

const IC_IT_DB: &str = "ic_it";
/// How long to wait for the data nodes at start.
const IC_IT_START_WAIT_MS: u32 = 30_000;
/// How many flushes a transaction may take before the test gives up.
const IC_IT_FLUSHES: u32 = 100;

fn cs(text: &str) -> CString {
  CString::new(text).expect("no NUL in the text")
}

/// Run SQL through the MySQL client, or `None` without one.
fn mysql(sql: &str) -> Option<String> {
  let command = match std::env::var("IC_TEST_MYSQL") {
    Ok(command) => command,
    Err(_) => {
      eprintln!("skipped: IC_TEST_MYSQL is not set");
      return None;
    }
  };
  let mut child = Command::new("sh")
    .arg("-c")
    .arg(format!("{} --batch --skip-column-names --raw", command))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("sh");
  child
    .stdin
    .take()
    .expect("stdin")
    .write_all(sql.as_bytes())
    .expect("write to the client");
  let out = child.wait_with_output().expect("wait for the client");
  assert!(
    out.status.success(),
    "mysql failed: {}",
    String::from_utf8_lossy(&out.stderr)
  );
  Some(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// The table the group works on, made afresh.
fn setup_capi_table() -> Option<()> {
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi;
     CREATE TABLE {db}.capi (
       id INT NOT NULL PRIMARY KEY,
       val INT,
       name VARCHAR(32),
       code INT NOT NULL,
       UNIQUE KEY capi_code (code)
     ) ENGINE=NDB;",
    db = IC_IT_DB
  ))?;
  Some(())
}

/// The global, connected and with a data node started, or `None`
/// without a connectstring.
fn connect() -> Option<*mut IcApidGlobal> {
  connect_with(|_| {})
}

/// As [`connect`], the options as `set` changes them from the defaults.
fn connect_with(set: fn(&mut IcGlobalOptions)) -> Option<*mut IcApidGlobal> {
  let text = match std::env::var("IC_TEST_CONNECTSTRING") {
    Ok(text) => text,
    Err(_) => {
      eprintln!("skipped: IC_TEST_CONNECTSTRING is not set");
      return None;
    }
  };
  let connect_string = cs(&text);
  let name = cs("ic_it_capi");
  let mut options = std::mem::MaybeUninit::<IcGlobalOptions>::uninit();
  let mut global: *mut IcApidGlobal = std::ptr::null_mut();
  let mut started: u32 = 0;
  // SAFETY: the pointers are to locals, the strings NUL-terminated.
  unsafe {
    ic_global_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcGlobalOptions>(),
    );
    let mut options = options.assume_init();
    set(&mut options);
    let mut tries: u32 = 0;
    loop {
      let ret = ic_apid_global_connect(
        connect_string.as_ptr(),
        name.as_ptr(),
        &options,
        &mut global,
      );
      if ret == 0 {
        break;
      }
      // The API node id the last test let go of may not be free yet.
      tries += 1;
      assert!(tries < 10, "could not connect: {}", message(ret));
      std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let ret = ic_apid_global_wait_for_started(
      global,
      IC_IT_START_WAIT_MS,
      true,
      &mut started,
    );
    assert_eq!(ret, 0);
  }
  assert!(started > 0, "no data node is started");
  Some(global)
}

fn message(code: i32) -> String {
  let mut buf = [0u8; 200];
  // SAFETY: the buffer is a local of the length given.
  unsafe {
    ic_error_message(code, buf.as_mut_ptr() as *mut c_char, buf.len());
    CStr::from_ptr(buf.as_ptr() as *const c_char)
      .to_string_lossy()
      .to_string()
  }
}

/// A field's id, by name.
///
/// # Safety
///
/// `table` is a table handle not yet freed.
unsafe fn field(table: *const IcTableDef, name: &str) -> u32 {
  let name = cs(name);
  let mut id: u32 = 0;
  // SAFETY: the caller's promise; the rest are locals.
  let ret = unsafe { ic_table_def_field_id(table, name.as_ptr(), &mut id) };
  assert_eq!(ret, 0, "no field {:?}", name);
  id
}

/// Put values given as text into a row.
///
/// # Safety
///
/// `rec` is a record handle not yet freed, `row` points to `len`
/// writable bytes.
unsafe fn put(
  rec: *const IcRecord,
  row: *mut u8,
  len: usize,
  values: &[(u32, &str)],
) {
  for (id, text) in values {
    let text = cs(text);
    // SAFETY: the caller's promise.
    let ret = unsafe { ic_record_put_text(rec, *id, text.as_ptr(), row, len) };
    assert_eq!(ret, 0, "field {} = {:?}: {}", id, text, message(ret));
  }
}

/// A field of a row, as text.
///
/// # Safety
///
/// As [`put`], the row readable.
unsafe fn get(
  rec: *const IcRecord,
  row: *const u8,
  len: usize,
  id: u32,
) -> String {
  let mut buf = [0u8; 100];
  // SAFETY: the caller's promise; the buffer is a local.
  unsafe {
    ic_record_get_text(
      rec,
      id,
      row,
      len,
      buf.as_mut_ptr() as *mut c_char,
      buf.len(),
    );
    CStr::from_ptr(buf.as_ptr() as *const c_char)
      .to_string_lossy()
      .to_string()
  }
}

/// Flush until the transaction is done, and give how it ended.
///
/// # Safety
///
/// `conn` is a connection handle not yet freed.
unsafe fn finish(conn: *mut IcApidConnection, trans: IcTransId) -> u32 {
  let mut flushes: u32 = 0;
  // SAFETY: the caller's promise.
  unsafe {
    while !ic_apid_transaction_is_done(conn, trans) {
      flushes += 1;
      assert!(flushes < IC_IT_FLUSHES, "the transaction did not finish");
      let ret = ic_apid_conn_flush(conn, 100, true, std::ptr::null_mut());
      assert_eq!(ret, 0, "flush: {}", message(ret));
    }
    ic_apid_transaction_state(conn, trans)
  }
}

/// What the read callback saw.
struct Seen {
  calls: u32,
  query: IcQueryId,
  conn: *mut IcApidConnection,
  val: String,
  rec: *const IcRecord,
  val_id: u32,
}

/// The read's callback: notes what it was given, and reads the row
/// from inside, as a C callback may.
unsafe extern "C" fn on_read(
  conn: *mut IcApidConnection,
  query: IcQueryId,
  user_ref: *mut c_void,
) {
  // SAFETY: the test gave a pointer to its `Seen`, alive throughout.
  let seen = unsafe { &mut *(user_ref as *mut Seen) };
  seen.calls += 1;
  seen.query = query;
  seen.conn = conn;
  let mut len: usize = 0;
  // SAFETY: the connection the callback runs on, and its own query.
  unsafe {
    let row = ic_apid_query_attr_row(conn, query, &mut len);
    seen.val = get(seen.rec, row, len, seen.val_id);
  }
}

#[test]
fn c_api_insert_read_update_delete_by_primary_and_unique_key() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    assert_eq!(ic_table_def_num_fields(table), 4);
    let id = field(table, "id");
    let val = field(table, "val");
    let name = field(table, "name");
    let code = field(table, "code");
    let mut info = std::mem::MaybeUninit::<IcFieldInfo>::uninit();
    let ret = ic_table_def_field(
      table,
      id,
      info.as_mut_ptr(),
      std::mem::size_of::<IcFieldInfo>(),
    );
    assert_eq!(ret, 0);
    let info = info.assume_init();
    assert!(info.primary_key);
    assert!(!info.nullable);
    assert_eq!(CStr::from_ptr(info.name).to_str().expect("UTF-8"), "id");

    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, std::ptr::null(), 0, &mut rec),
      0
    );

    // An insert, in a transaction placed by the key.
    let mut query: IcQueryId = 0;
    assert_eq!(ic_apid_query_create(conn, table, rec, rec, &mut query), 0);
    let mut key_len: usize = 0;
    let mut attr_len: usize = 0;
    let key = ic_apid_query_key_row(conn, query, &mut key_len);
    let attr = ic_apid_query_attr_row(conn, query, &mut attr_len);
    assert!(!key.is_null() && !attr.is_null());
    assert_eq!(key_len, ic_record_row_size(rec) as usize);
    let values = [(id, "1"), (val, "10"), (name, "one"), (code, "100")];
    put(rec, key, key_len, &values);
    put(rec, attr, attr_len, &values);
    let mut write = std::mem::MaybeUninit::<IcWriteKeyArgs>::uninit();
    ic_write_key_args_init(
      write.as_mut_ptr(),
      std::mem::size_of::<IcWriteKeyArgs>(),
    );
    let mut write = write.assume_init();
    write.kind = IC_WRITE_KIND_INSERT;
    let hint = ic_apid_conn_hint_for_key(conn, table, rec, key, key_len);
    assert_eq!(hint.kind, IC_HINT_PARTITION, "an INT key is placed");
    let mut trans: IcTransId = 0;
    assert_eq!(
      ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
      0
    );
    let ret = ic_apid_conn_write_key(conn, query, trans, &write);
    assert_eq!(ret, 0, "insert: {}", message(ret));
    assert_eq!(ic_apid_query_state(conn, query), IC_QUERY_DEFINED);
    assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
    assert_eq!(finish(conn, trans), IC_COMMIT_STATE_COMMITTED);
    assert_eq!(ic_apid_transaction_error(conn, trans), 0);
    assert!(ic_apid_transaction_gci(conn, trans) > 0);
    let mut done: IcQueryId = 0;
    assert!(ic_apid_conn_get_next_executed_query(conn, &mut done));
    assert_eq!(done, query);
    assert_eq!(ic_apid_query_error(conn, query), 0);
    assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
    let seen_sql = mysql(&format!(
      "SELECT val, name FROM {}.capi WHERE id = 1",
      IC_IT_DB
    ));
    assert_eq!(seen_sql, Some("10\tone".to_string()));

    // A committed read, its completion through a callback.
    let mut seen = Seen {
      calls: 0,
      query: 0,
      conn: std::ptr::null_mut(),
      val: String::new(),
      rec,
      val_id: val,
    };
    let mut read = std::mem::MaybeUninit::<IcReadKeyArgs>::uninit();
    ic_read_key_args_init(
      read.as_mut_ptr(),
      std::mem::size_of::<IcReadKeyArgs>(),
    );
    let mut read = read.assume_init();
    read.kind = IC_READ_KIND_COMMITTED;
    read.callback = Some(on_read);
    read.user_ref = &mut seen as *mut Seen as *mut c_void;
    assert_eq!(
      ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
      0
    );
    let ret = ic_apid_conn_read_key(conn, query, trans, &read);
    assert_eq!(ret, 0, "read: {}", message(ret));
    assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
    assert_eq!(finish(conn, trans), IC_COMMIT_STATE_COMMITTED);
    assert_eq!(seen.calls, 1, "the callback ran once");
    assert_eq!(seen.query, query);
    assert_eq!(seen.conn, conn, "with the connection's own handle");
    assert_eq!(seen.val, "10");
    assert!(
      !ic_apid_conn_get_next_executed_query(conn, &mut done),
      "a query with a callback is not on the executed list"
    );
    assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);

    // Through the unique index, synchronously.
    let index_name = cs("capi_code$unique");
    let mut index: *mut IcIndexDef = std::ptr::null_mut();
    let ret = ic_apid_conn_index_bind(
      conn,
      db.as_ptr(),
      index_name.as_ptr(),
      table_name.as_ptr(),
      &mut index,
    );
    assert_eq!(ret, 0, "index bind: {}", message(ret));
    let mut key_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &code, 1, &mut key_rec), 0);
    let mut index_key = vec![0u8; ic_record_row_size(key_rec) as usize];
    put(
      key_rec,
      index_key.as_mut_ptr(),
      index_key.len(),
      &[(code, "100")],
    );
    let mut out = vec![0u8; ic_record_row_size(rec) as usize];
    let mut found = false;
    let ret = ic_apid_conn_read_unique_committed(
      conn,
      index,
      key_rec,
      index_key.as_ptr(),
      index_key.len(),
      rec,
      out.as_mut_ptr(),
      out.len(),
      &mut found,
    );
    assert_eq!(ret, 0, "unique read: {}", message(ret));
    assert!(found);
    assert_eq!(get(rec, out.as_ptr(), out.len(), id), "1");
    assert_eq!(get(rec, out.as_ptr(), out.len(), name), "'one'");

    // An update and a delete, synchronously.
    let mut row = vec![0u8; ic_record_row_size(rec) as usize];
    put(
      rec,
      row.as_mut_ptr(),
      row.len(),
      &[(id, "1"), (val, "11"), (name, "NULL"), (code, "100")],
    );
    let ret = ic_apid_conn_write(
      conn,
      IC_WRITE_KIND_UPDATE,
      rec,
      row.as_ptr(),
      row.len(),
      rec,
      row.as_ptr(),
      row.len(),
    );
    assert_eq!(ret, 0, "update: {}", message(ret));
    let seen_sql = mysql(&format!(
      "SELECT val, name IS NULL FROM {}.capi WHERE id = 1",
      IC_IT_DB
    ));
    assert_eq!(seen_sql, Some("11\t1".to_string()));
    let ret = ic_apid_conn_write(
      conn,
      IC_WRITE_KIND_INSERT,
      rec,
      row.as_ptr(),
      row.len(),
      rec,
      row.as_ptr(),
      row.len(),
    );
    assert_eq!(ret, IC_NDB_ERROR_ROW_EXISTS, "a second insert is refused");
    assert!(!message(ret).is_empty());
    assert_eq!(ic_error_category(ret), IC_ERROR_CATEGORY_USER);
    let ret = ic_apid_conn_write(
      conn,
      IC_WRITE_KIND_DELETE,
      rec,
      row.as_ptr(),
      row.len(),
      rec,
      row.as_ptr(),
      row.len(),
    );
    assert_eq!(ret, 0, "delete: {}", message(ret));
    let ret = ic_apid_conn_read_committed(
      conn,
      rec,
      row.as_ptr(),
      row.len(),
      rec,
      out.as_mut_ptr(),
      out.len(),
      &mut found,
    );
    assert_eq!(ret, 0);
    assert!(!found, "gone");

    assert_eq!(ic_apid_query_free(conn, query), 0);
    ic_record_free(key_rec);
    ic_record_free(rec);
    ic_index_def_free(index);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

#[test]
fn c_api_stale_ids_are_refused() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi");
  // SAFETY: as in the test above.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    assert_eq!(
      ic_apid_conn_table_bind(
        conn,
        db.as_ptr(),
        table_name.as_ptr(),
        &mut table
      ),
      0
    );
    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, std::ptr::null(), 0, &mut rec),
      0
    );
    let mut query: IcQueryId = 0;
    assert_eq!(ic_apid_query_create(conn, table, rec, rec, &mut query), 0);
    assert_eq!(ic_apid_query_state(conn, query), IC_QUERY_IDLE);
    assert_eq!(ic_apid_query_free(conn, query), 0);
    assert_ne!(ic_apid_query_free(conn, query), 0, "freed already");
    assert_eq!(ic_apid_query_state(conn, query), IC_QUERY_UNKNOWN);
    let mut len: usize = 9;
    assert!(ic_apid_query_key_row(conn, query, &mut len).is_null());
    assert_eq!(len, 0);
    // However often its slot is used again, the id stays refused: more
    // times than eight bits of generation would tell apart.
    let mut again: u32 = 0;
    while again < 300 {
      let mut other: IcQueryId = 0;
      assert_eq!(ic_apid_query_create(conn, table, rec, rec, &mut other), 0);
      assert_ne!(other, query, "a new id, use {}", again);
      assert_eq!(ic_apid_query_state(conn, query), IC_QUERY_UNKNOWN);
      assert_eq!(ic_apid_query_free(conn, other), 0);
      again += 1;
    }

    // A transaction with nothing in it ends at once when committed.
    let any = IcTransactionHint {
      kind: IC_HINT_ANY,
      value: 0,
    };
    let mut trans: IcTransId = 0;
    assert_eq!(
      ic_apid_conn_start_transaction(conn, any, std::ptr::null(), &mut trans),
      0
    );
    assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
    assert_eq!(finish(conn, trans), IC_COMMIT_STATE_COMMITTED);
    assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
    assert_ne!(ic_apid_conn_close_transaction(conn, trans), 0);
    assert_eq!(
      ic_apid_transaction_state(conn, trans),
      IC_COMMIT_STATE_UNKNOWN
    );
    assert!(ic_apid_transaction_is_done(conn, trans));

    // Text that does not fit its field.
    let mut row = vec![0u8; ic_record_row_size(rec) as usize];
    let text = cs("not a number");
    let id = field(table, "id");
    assert_eq!(
      ic_record_put_text(rec, id, text.as_ptr(), row.as_mut_ptr(), row.len()),
      IC_ERROR_BAD_TEXT
    );

    ic_record_free(rec);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

#[test]
fn c_api_an_executor_runs_requests_for_threads_without_connections() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi");
  let index_name = cs("capi_code$unique");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let mut options = options.assume_init();
    options.in_flight = 32;
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    let ret = ic_apid_executor_start(global, &options, &mut executor);
    assert_eq!(ret, 0, "start: {}", message(ret));
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_submitter_table_bind(
      submitter,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let id = field(table, "id");
    let val = field(table, "val");
    let name = field(table, "name");
    let code = field(table, "code");
    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, std::ptr::null(), 0, &mut rec),
      0
    );
    let mut shape: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(ic_op_shape_create(table, rec, rec, &mut shape), 0);

    // Two inserts in one request: one transaction.
    let mut request: *mut IcRequest = std::ptr::null_mut();
    assert_eq!(ic_request_create(&mut request), 0);
    for (key, value, text, unique) in
      [("1", "10", "one", "100"), ("2", "20", "two", "200")]
    {
      let mut op: u32 = 99;
      assert_eq!(
        ic_request_add_write(request, shape, IC_WRITE_KIND_INSERT, &mut op),
        0
      );
      let mut key_len: usize = 0;
      let mut attr_len: usize = 0;
      let key_row = ic_request_key_row(request, op, &mut key_len);
      let attr_row = ic_request_attr_row(request, op, &mut attr_len);
      assert_eq!(key_len, ic_record_row_size(rec) as usize);
      let values = [(id, key), (val, value), (name, text), (code, unique)];
      put(rec, key_row, key_len, &values);
      put(rec, attr_row, attr_len, &values);
    }
    assert_eq!(ic_request_num_ops(request), 2);
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, 0, "insert: {}", message(ret));
    assert_eq!(ic_request_state(request), IC_COMMIT_STATE_COMMITTED);
    assert!(ic_request_gci(request) > 0);
    assert_eq!(
      mysql(&format!(
        "SELECT id, val FROM {}.capi ORDER BY id",
        IC_IT_DB
      )),
      Some("1\t10\n2\t20".to_string())
    );

    // Run again: the same inserts now find their rows there.
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, IC_NDB_ERROR_ROW_EXISTS);
    assert_eq!(ic_request_state(request), IC_COMMIT_STATE_ROLLED_BACK);

    // A read by primary key, and one of a row not there, which leaves
    // the transaction committed.
    assert_eq!(ic_request_clear(request), 0);
    let mut first: u32 = 0;
    let mut missing: u32 = 0;
    assert_eq!(
      ic_request_add_read(request, shape, IC_READ_KIND_COMMITTED, &mut first),
      0
    );
    assert_eq!(
      ic_request_add_read(request, shape, IC_READ_KIND_COMMITTED, &mut missing),
      0
    );
    let mut len: usize = 0;
    let row = ic_request_key_row(request, first, &mut len);
    put(rec, row, len, &[(id, "2")]);
    let row = ic_request_key_row(request, missing, &mut len);
    put(rec, row, len, &[(id, "3")]);
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, 0, "read: {}", message(ret));
    assert_eq!(ic_request_op_error(request, first), 0);
    assert!(ic_request_op_result_len(request, first) > 0);
    let row = ic_request_attr_row(request, first, &mut len);
    assert_eq!(get(rec, row, len, val), "20");
    assert_eq!(get(rec, row, len, name), "'two'");
    assert_eq!(
      ic_request_op_error(request, missing),
      IC_NDB_ERROR_NO_SUCH_ROW
    );

    // Through the unique index.
    let mut index: *mut IcIndexDef = std::ptr::null_mut();
    let ret = ic_apid_submitter_index_bind(
      submitter,
      db.as_ptr(),
      index_name.as_ptr(),
      table_name.as_ptr(),
      &mut index,
    );
    assert_eq!(ret, 0, "index bind: {}", message(ret));
    let mut key_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &code, 1, &mut key_rec), 0);
    let mut unique: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(
      ic_op_shape_create_unique(index, key_rec, rec, &mut unique),
      0
    );
    assert_eq!(ic_request_clear(request), 0);
    let mut through: u32 = 0;
    assert_eq!(
      ic_request_add_read(
        request,
        unique,
        IC_READ_KIND_COMMITTED,
        &mut through
      ),
      0
    );
    let row = ic_request_key_row(request, through, &mut len);
    put(key_rec, row, len, &[(code, "100")]);
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, 0, "read through the index: {}", message(ret));
    let row = ic_request_attr_row(request, through, &mut len);
    assert_eq!(get(rec, row, len, id), "1");

    let mut stats = std::mem::MaybeUninit::<IcExecutorStats>::uninit();
    assert_eq!(
      ic_apid_executor_stats(
        executor,
        stats.as_mut_ptr(),
        std::mem::size_of::<IcExecutorStats>()
      ),
      0
    );
    let stats = stats.assume_init();
    assert_eq!(stats.completed, 4);
    assert_eq!(stats.refused, 0);

    // Once the executor is freed, its submitter refuses, and the request
    // is left as it was.
    ic_apid_executor_free(executor);
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, IC_ERROR_EXECUTOR_STOPPED);
    assert_eq!(ic_request_num_ops(request), 1);

    ic_request_free(request);
    ic_op_shape_free(unique);
    ic_op_shape_free(shape);
    ic_record_free(key_rec);
    ic_record_free(rec);
    ic_index_def_free(index);
    ic_table_def_free(table);
    ic_apid_submitter_free(submitter);
    ic_apid_global_free(global);
  }
}

/// Rows in the `capi_scan` table.
const IC_IT_CAPI_SCAN_ROWS: u64 = 300;

/// The table the scan test reads: `IC_IT_CAPI_SCAN_ROWS` rows, id 1 up
/// and val ten times the id, so that every row's val sums to a known
/// total.
fn setup_capi_scan_table() -> Option<()> {
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi_scan;
     CREATE TABLE {db}.capi_scan (
       id INT NOT NULL PRIMARY KEY,
       val INT NOT NULL
     ) ENGINE=NDB;
     INSERT INTO {db}.capi_scan
       WITH RECURSIVE seq (n) AS
         (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < {rows})
       SELECT n, n * 10 FROM seq;",
    db = IC_IT_DB,
    rows = IC_IT_CAPI_SCAN_ROWS
  ))?;
  Some(())
}

/// The sum of every id, 1 up.
fn id_sum() -> u64 {
  IC_IT_CAPI_SCAN_ROWS * (IC_IT_CAPI_SCAN_ROWS + 1) / 2
}

/// What the scan callback saw.
struct BatchesSeen {
  batches: u32,
  rows: u64,
  ids: u64,
  scan: IcScanId,
  rec: *const IcRecord,
  id: u32,
}

/// The scan's callback: reads the batch's rows from inside, as a C
/// callback may, and hands it back.
unsafe extern "C" fn on_batch(
  conn: *mut IcApidConnection,
  batch: IcScanBatchId,
  user_ref: *mut c_void,
) {
  // SAFETY: the test gave a pointer to its `BatchesSeen`, alive
  // throughout.
  let seen = unsafe { &mut *(user_ref as *mut BatchesSeen) };
  seen.batches += 1;
  // SAFETY: the connection the callback runs on.
  assert_eq!(unsafe { ic_apid_scan_batch_scan(conn, batch) }, seen.scan);
  let mut more = false;
  let mut len: usize = 0;
  // SAFETY: the connection the callback runs on, and its own batch.
  unsafe {
    loop {
      let ret = ic_apid_conn_next_scan_row(conn, batch, &mut more);
      assert_eq!(ret, 0, "a row: {}", message(ret));
      if !more {
        break;
      }
      let row = ic_apid_scan_row(conn, seen.scan, &mut len);
      seen.rows += 1;
      seen.ids += get(seen.rec, row, len, seen.id)
        .parse::<u64>()
        .expect("an id");
    }
    assert_eq!(ic_apid_conn_release_scan_batch(conn, batch), 0);
  }
}

#[test]
fn c_api_scan_on_a_connection_and_through_an_executor() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_scan_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi_scan");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let id = field(table, "id");
    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, std::ptr::null(), 0, &mut rec),
      0
    );
    let row_size = ic_record_row_size(rec) as usize;
    let mut scan: IcScanId = 0;
    let ret = ic_apid_scan_create(conn, table, rec, &mut scan);
    assert_eq!(ret, 0, "create: {}", message(ret));
    assert_eq!(ic_apid_scan_state(conn, scan), IC_SCAN_IDLE);
    let mut args = std::mem::MaybeUninit::<IcScanArgs>::uninit();
    ic_scan_args_init(args.as_mut_ptr(), std::mem::size_of::<IcScanArgs>());
    let mut args = args.assume_init();
    args.batch_rows = 50;
    args.timeout_ms = 30_000;

    // Row by row, in each lock mode.
    for lock in [
      IC_SCAN_LOCK_COMMITTED,
      IC_SCAN_LOCK_SHARED,
      IC_SCAN_LOCK_EXCLUSIVE,
    ] {
      args.lock = lock;
      let ret = ic_apid_conn_start_scan(conn, scan, &args);
      assert_eq!(ret, 0, "start: {}", message(ret));
      // Running: not to be freed.
      assert_eq!(ic_apid_scan_free(conn, scan), IC_ERROR_SCAN_ACTIVE);
      let mut more = true;
      let mut ids: u64 = 0;
      let mut rows: u64 = 0;
      let mut len: usize = 0;
      loop {
        let ret = ic_apid_conn_next_row(conn, scan, &mut more);
        assert_eq!(ret, 0, "next row: {}", message(ret));
        if !more {
          break;
        }
        let row = ic_apid_scan_row(conn, scan, &mut len);
        assert_eq!(len, row_size);
        ids += get(rec, row, len, id).parse::<u64>().expect("an id");
        rows += 1;
      }
      assert_eq!(rows, IC_IT_CAPI_SCAN_ROWS, "lock {}", lock);
      assert_eq!(ids, id_sum());
      assert!(ic_apid_scan_is_done(conn, scan));
      assert_eq!(ic_apid_scan_state(conn, scan), IC_SCAN_DONE);
      assert_eq!(ic_apid_scan_error(conn, scan), 0);
      assert_eq!(ic_apid_scan_rows_read(conn, scan), IC_IT_CAPI_SCAN_ROWS);
    }

    // A batch at a time from the ready list, into the program's row.
    args.lock = IC_SCAN_LOCK_COMMITTED;
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut row = vec![0u8; row_size];
    let mut rows: u64 = 0;
    let mut ids: u64 = 0;
    let mut polls: u32 = 0;
    while !ic_apid_scan_is_done(conn, scan) {
      polls += 1;
      assert!(polls < 300, "the scan did not end");
      ic_apid_conn_flush(conn, 100, true, std::ptr::null_mut());
      let mut batch: IcScanBatchId = 0;
      while ic_apid_conn_get_next_scan_batch(conn, &mut batch) {
        assert!(ic_apid_scan_batch_rows(conn, batch) <= 50);
        let mut more = true;
        loop {
          let ret = ic_apid_conn_next_scan_row_into(
            conn,
            batch,
            row.as_mut_ptr(),
            row.len(),
            &mut more,
          );
          assert_eq!(ret, 0, "a row: {}", message(ret));
          if !more {
            break;
          }
          ids += get(rec, row.as_ptr(), row.len(), id)
            .parse::<u64>()
            .expect("an id");
          rows += 1;
        }
        assert_eq!(ic_apid_conn_release_scan_batch(conn, batch), 0);
      }
    }
    assert_eq!(rows, IC_IT_CAPI_SCAN_ROWS);
    assert_eq!(ids, id_sum());

    // To a callback, which reads and hands back each batch.
    let mut seen = BatchesSeen {
      batches: 0,
      rows: 0,
      ids: 0,
      scan,
      rec,
      id,
    };
    args.callback = Some(on_batch);
    args.user_ref = &mut seen as *mut BatchesSeen as *mut c_void;
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut polls: u32 = 0;
    while !ic_apid_scan_is_done(conn, scan) {
      polls += 1;
      assert!(polls < 300, "the callback scan did not end");
      ic_apid_conn_flush(conn, 100, true, std::ptr::null_mut());
    }
    assert_eq!(seen.rows, IC_IT_CAPI_SCAN_ROWS);
    assert_eq!(seen.ids, id_sum());
    assert!(seen.batches >= 6, "{} batches", seen.batches);
    args.callback = None;
    args.user_ref = std::ptr::null_mut();

    // Closed early: done with no error.
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut more = false;
    assert_eq!(ic_apid_conn_next_row(conn, scan, &mut more), 0);
    assert!(more);
    assert_eq!(ic_apid_conn_close_scan(conn, scan), 0);
    let mut polls: u32 = 0;
    while !ic_apid_scan_is_done(conn, scan) {
      polls += 1;
      assert!(polls < 300, "the close did not end");
      ic_apid_conn_flush(conn, 100, true, std::ptr::null_mut());
    }
    assert_eq!(ic_apid_scan_error(conn, scan), 0);
    assert_eq!(ic_apid_scan_free(conn, scan), 0);
    assert_eq!(ic_apid_scan_state(conn, scan), IC_SCAN_UNKNOWN);

    // Rows taken over from an exclusive scan on a transaction: each row's
    // val set to its id, then committed.
    let mut taken: IcScanId = 0;
    assert_eq!(ic_apid_scan_create(conn, table, rec, &mut taken), 0);
    let any = IcTransactionHint {
      kind: IC_HINT_ANY,
      value: 0,
    };
    let mut trans: IcTransId = 0;
    let ret = ic_apid_conn_start_transaction(conn, any, table, &mut trans);
    assert_eq!(ret, 0, "start a transaction: {}", message(ret));
    let mut queries: Vec<IcQueryId> = Vec::new();
    while (queries.len() as u64) < IC_IT_CAPI_SCAN_ROWS {
      let mut q: IcQueryId = 0;
      assert_eq!(ic_apid_query_create(conn, table, rec, rec, &mut q), 0);
      queries.push(q);
    }
    let mut takeover = std::mem::MaybeUninit::<IcTakeoverArgs>::uninit();
    ic_takeover_args_init(
      takeover.as_mut_ptr(),
      std::mem::size_of::<IcTakeoverArgs>(),
    );
    let takeover = takeover.assume_init();
    let val = field(table, "val");
    args.lock = IC_SCAN_LOCK_EXCLUSIVE;
    args.trans = trans;
    assert_eq!(ic_apid_conn_start_scan(conn, taken, &args), 0);
    // None read yet: nothing to take over.
    assert_eq!(
      ic_apid_conn_update_scan_row(conn, queries[0], taken, &takeover),
      IC_ERROR_NO_SCAN_ROW
    );
    let mut used: usize = 0;
    loop {
      let mut more = false;
      let ret = ic_apid_conn_next_row(conn, taken, &mut more);
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      let mut len: usize = 0;
      let row = ic_apid_scan_row(conn, taken, &mut len);
      let id_text = get(rec, row, len, id);
      let q = queries[used];
      used += 1;
      let mut attr_len: usize = 0;
      let attr = ic_apid_query_attr_row(conn, q, &mut attr_len);
      put(rec, attr, attr_len, &[(id, &id_text), (val, &id_text)]);
      let ret = ic_apid_conn_update_scan_row(conn, q, taken, &takeover);
      assert_eq!(ret, 0, "update the row: {}", message(ret));
    }
    assert_eq!(used as u64, IC_IT_CAPI_SCAN_ROWS);
    // The scan ended only once every batch's takeovers were confirmed.
    for q in &queries {
      assert_eq!(ic_apid_query_state(conn, *q), IC_QUERY_COMPLETED);
      assert_eq!(ic_apid_query_error(conn, *q), 0);
    }
    assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
    assert_eq!(finish(conn, trans), IC_COMMIT_STATE_COMMITTED);
    assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
    assert_eq!(
      mysql(&format!("SELECT SUM(val) FROM {}.capi_scan", IC_IT_DB)),
      Some(id_sum().to_string())
    );
    let mut q: IcQueryId = 0;
    while ic_apid_conn_get_next_executed_query(conn, &mut q) {}
    for q in queries {
      assert_eq!(ic_apid_query_free(conn, q), 0);
    }
    assert_eq!(ic_apid_scan_free(conn, taken), 0);
    args.lock = IC_SCAN_LOCK_COMMITTED;
    args.trans = IC_NO_TRANS;

    // Through an executor, with a reader.
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let options = options.assume_init();
    assert_eq!(options.scans, 64);
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    let ret = ic_apid_executor_start(global, &options, &mut executor);
    assert_eq!(ret, 0, "start: {}", message(ret));
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut shape: *mut IcScanShape = std::ptr::null_mut();
    assert_eq!(ic_scan_shape_create(table, rec, &mut shape), 0);
    let mut reader: *mut IcScanReader = std::ptr::null_mut();
    assert_eq!(ic_scan_reader_create(shape, &mut reader), 0);
    assert!(ic_scan_reader_is_done(reader));
    for read_ahead in [false, true] {
      args.read_ahead = read_ahead;
      let ret = ic_apid_submitter_scan(submitter, reader, &args);
      assert_eq!(ret, 0, "scan: {}", message(ret));
      let mut more = true;
      let mut rows: u64 = 0;
      let mut ids: u64 = 0;
      let mut len: usize = 0;
      loop {
        let ret = ic_scan_reader_next_row(reader, &mut more);
        assert_eq!(ret, 0, "next row: {}", message(ret));
        if !more {
          break;
        }
        let row = ic_scan_reader_row(reader, &mut len);
        ids += get(rec, row, len, id).parse::<u64>().expect("an id");
        rows += 1;
      }
      assert_eq!(rows, IC_IT_CAPI_SCAN_ROWS);
      assert_eq!(ids, id_sum());
      assert_eq!(ic_scan_reader_rows_read(reader), IC_IT_CAPI_SCAN_ROWS);
      assert_eq!(ic_scan_reader_error(reader), 0);
      assert!(ic_scan_reader_is_done(reader));
    }
    // Read ahead with a lock is refused.
    args.lock = IC_SCAN_LOCK_SHARED;
    assert_eq!(
      ic_apid_submitter_scan(submitter, reader, &args),
      IC_ERROR_NOT_SUPPORTED
    );
    args.read_ahead = false;
    // A close part way, then the reader runs again into a row of the
    // program's.
    assert_eq!(ic_apid_submitter_scan(submitter, reader, &args), 0);
    let mut more = false;
    assert_eq!(ic_scan_reader_next_row(reader, &mut more), 0);
    assert!(more);
    assert_eq!(
      ic_apid_submitter_scan(submitter, reader, &args),
      IC_ERROR_SCAN_ACTIVE
    );
    assert_eq!(ic_scan_reader_close(reader), 0);
    assert!(ic_scan_reader_is_done(reader));
    assert_eq!(ic_apid_submitter_scan(submitter, reader, &args), 0);
    let mut rows: u64 = 0;
    loop {
      let ret = ic_scan_reader_next_row_into(
        reader,
        row.as_mut_ptr(),
        row.len(),
        &mut more,
      );
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      rows += 1;
    }
    assert_eq!(rows, IC_IT_CAPI_SCAN_ROWS);
    let mut stats = std::mem::MaybeUninit::<IcExecutorStats>::uninit();
    assert_eq!(
      ic_apid_executor_stats(
        executor,
        stats.as_mut_ptr(),
        std::mem::size_of::<IcExecutorStats>()
      ),
      0
    );
    let stats = stats.assume_init();
    assert_eq!(stats.scans, 4);

    ic_scan_reader_free(reader);
    ic_scan_shape_free(shape);
    ic_apid_submitter_free(submitter);
    ic_apid_executor_free(executor);
    ic_record_free(rec);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

/// Read a connection's scan row by row: how many rows, and the sum of
/// their ids.
///
/// # Safety
///
/// `conn`, `scan` and `rec` are alive; the scan's run has been started.
unsafe fn read_all(
  conn: *mut IcApidConnection,
  scan: IcScanId,
  rec: *const IcRecord,
  id: u32,
) -> (u64, u64) {
  let mut rows: u64 = 0;
  let mut ids: u64 = 0;
  let mut more = true;
  let mut len: usize = 0;
  // SAFETY: the caller's promise.
  unsafe {
    loop {
      let ret = ic_apid_conn_next_row(conn, scan, &mut more);
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      let row = ic_apid_scan_row(conn, scan, &mut len);
      ids += get(rec, row, len, id).parse::<u64>().expect("an id");
      rows += 1;
    }
  }
  (rows, ids)
}

#[test]
fn c_api_continuous_scan_on_a_connection_and_through_an_executor() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_scan_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi_scan");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let id = field(table, "id");
    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, std::ptr::null(), 0, &mut rec),
      0
    );
    let mut scan: IcScanId = 0;
    assert_eq!(ic_apid_scan_create(conn, table, rec, &mut scan), 0);
    let mut args = std::mem::MaybeUninit::<IcScanArgs>::uninit();
    ic_scan_args_init(args.as_mut_ptr(), std::mem::size_of::<IcScanArgs>());
    let mut args = args.assume_init();
    assert!(!args.continuous, "off by default");
    // Small batches, so that each fragment's batches go round its four
    // receivers more than once.
    args.continuous = true;
    args.batch_rows = 5;
    args.timeout_ms = 30_000;
    let mut run: u32 = 0;
    while run < 2 {
      assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
      let (rows, ids) = read_all(conn, scan, rec, id);
      assert_eq!(rows, IC_IT_CAPI_SCAN_ROWS);
      assert_eq!(ids, id_sum());
      assert_eq!(ic_apid_scan_error(conn, scan), 0);
      run += 1;
    }
    // For committed reads only.
    args.lock = IC_SCAN_LOCK_SHARED;
    assert_eq!(
      ic_apid_conn_start_scan(conn, scan, &args),
      IC_ERROR_NOT_SUPPORTED
    );
    args.lock = IC_SCAN_LOCK_COMMITTED;
    assert_eq!(ic_apid_scan_free(conn, scan), 0);

    // Through an executor, with a reader.
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let options = options.assume_init();
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    let ret = ic_apid_executor_start(global, &options, &mut executor);
    assert_eq!(ret, 0, "start: {}", message(ret));
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut shape: *mut IcScanShape = std::ptr::null_mut();
    assert_eq!(ic_scan_shape_create(table, rec, &mut shape), 0);
    let mut reader: *mut IcScanReader = std::ptr::null_mut();
    assert_eq!(ic_scan_reader_create(shape, &mut reader), 0);
    let ret = ic_apid_submitter_scan(submitter, reader, &args);
    assert_eq!(ret, 0, "scan: {}", message(ret));
    let mut more = true;
    let mut rows: u64 = 0;
    let mut ids: u64 = 0;
    let mut len: usize = 0;
    loop {
      let ret = ic_scan_reader_next_row(reader, &mut more);
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      let row = ic_scan_reader_row(reader, &mut len);
      ids += get(rec, row, len, id).parse::<u64>().expect("an id");
      rows += 1;
    }
    assert_eq!(rows, IC_IT_CAPI_SCAN_ROWS);
    assert_eq!(ids, id_sum());
    assert_eq!(ic_scan_reader_error(reader), 0);
    // Not with read_ahead, nor with a lock.
    args.read_ahead = true;
    assert_eq!(
      ic_apid_submitter_scan(submitter, reader, &args),
      IC_ERROR_NOT_SUPPORTED
    );
    args.read_ahead = false;
    args.lock = IC_SCAN_LOCK_EXCLUSIVE;
    assert_eq!(
      ic_apid_submitter_scan(submitter, reader, &args),
      IC_ERROR_NOT_SUPPORTED
    );

    ic_scan_reader_free(reader);
    ic_scan_shape_free(shape);
    ic_apid_submitter_free(submitter);
    ic_apid_executor_free(executor);
    ic_record_free(rec);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

/// Rows in the `capi_range` table, and how many share each value of a.
const IC_IT_CAPI_RANGE_ROWS: u64 = 300;
const IC_IT_CAPI_RANGE_EACH: u64 = 10;

/// The table the index scan test reads: id 1 up, a the id modulo 30,
/// with an ordered index over a.
fn setup_capi_range_table() -> Option<()> {
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi_range;
     CREATE TABLE {db}.capi_range (
       id INT NOT NULL PRIMARY KEY,
       a INT NOT NULL,
       KEY ix_a (a)
     ) ENGINE=NDB;
     INSERT INTO {db}.capi_range
       WITH RECURSIVE seq (n) AS
         (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < {rows})
       SELECT n, n % 30 FROM seq;",
    db = IC_IT_DB,
    rows = IC_IT_CAPI_RANGE_ROWS
  ))?;
  Some(())
}

/// A range of one column, both bounds inclusive, as `range_no`.
fn one_column_range(range_no: u32) -> IcScanRange {
  let mut range = std::mem::MaybeUninit::<IcScanRange>::uninit();
  // SAFETY: a local, its size given.
  unsafe {
    ic_scan_range_init(range.as_mut_ptr(), std::mem::size_of::<IcScanRange>());
  }
  // SAFETY: filled by ic_scan_range_init above.
  let mut range = unsafe { range.assume_init() };
  range.low_columns = 1;
  range.low_inclusive = true;
  range.high_columns = 1;
  range.high_inclusive = true;
  range.range_no = range_no;
  range
}

/// True if `values` never fall, or with `descending` never rise.
fn in_order(values: &[u64], descending: bool) -> bool {
  let mut at: usize = 1;
  while at < values.len() {
    let rises = values[at] >= values[at - 1];
    let falls = values[at] <= values[at - 1];
    if (descending && !falls) || (!descending && !rises) {
      return false;
    }
    at += 1;
  }
  true
}

#[test]
fn c_api_index_scans_on_a_connection_and_through_an_executor() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_range_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi_range");
  let index_name = cs("ix_a");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let mut index: *mut IcIndexDef = std::ptr::null_mut();
    let ret = ic_apid_conn_index_bind(
      conn,
      db.as_ptr(),
      index_name.as_ptr(),
      table_name.as_ptr(),
      &mut index,
    );
    assert_eq!(ret, 0, "index bind: {}", message(ret));
    let a = field(table, "a");
    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, std::ptr::null(), 0, &mut rec),
      0
    );
    let mut key_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &a, 1, &mut key_rec), 0);
    let key_size = ic_record_row_size(key_rec) as usize;
    let mut low = vec![0u8; key_size];
    let mut high = vec![0u8; key_size];
    put(key_rec, low.as_mut_ptr(), key_size, &[(a, "5")]);
    put(key_rec, high.as_mut_ptr(), key_size, &[(a, "9")]);
    let mut scan: IcScanId = 0;
    let ret = ic_apid_index_scan_create(conn, index, key_rec, rec, &mut scan);
    assert_eq!(ret, 0, "create: {}", message(ret));
    let mut args = std::mem::MaybeUninit::<IcScanArgs>::uninit();
    ic_scan_args_init(args.as_mut_ptr(), std::mem::size_of::<IcScanArgs>());
    let mut args = args.assume_init();
    assert!(!args.ordered && !args.descending);
    args.batch_rows = 4;
    args.timeout_ms = 30_000;
    let range = one_column_range(0);

    // a from 5 to 9, in the index's order both ways.
    for descending in [false, true] {
      let ret = ic_apid_conn_add_scan_range(
        conn,
        scan,
        &range,
        low.as_ptr(),
        low.len(),
        high.as_ptr(),
        high.len(),
      );
      assert_eq!(ret, 0, "add a range: {}", message(ret));
      args.ordered = true;
      args.descending = descending;
      assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
      let mut values: Vec<u64> = Vec::new();
      loop {
        let mut more = false;
        let ret = ic_apid_conn_next_row(conn, scan, &mut more);
        assert_eq!(ret, 0, "next row: {}", message(ret));
        if !more {
          break;
        }
        let mut len: usize = 0;
        let row = ic_apid_scan_row(conn, scan, &mut len);
        values.push(get(rec, row, len, a).parse::<u64>().expect("a value"));
      }
      assert_eq!(values.len() as u64, 5 * IC_IT_CAPI_RANGE_EACH);
      assert!(in_order(&values, descending), "{:?}", values);
      assert_eq!(ic_apid_scan_error(conn, scan), 0);
    }

    // Two numbered ranges, each row's number given back: 3 for a = 20,
    // 1 for a = 2, the ranges added in the order of their numbers.
    let mut two = vec![0u8; key_size];
    let mut twenty = vec![0u8; key_size];
    put(key_rec, two.as_mut_ptr(), key_size, &[(a, "2")]);
    put(key_rec, twenty.as_mut_ptr(), key_size, &[(a, "20")]);
    for (range_no, row) in [(1u32, &two), (3u32, &twenty)] {
      let ret = ic_apid_conn_add_scan_range(
        conn,
        scan,
        &one_column_range(range_no),
        row.as_ptr(),
        row.len(),
        row.as_ptr(),
        row.len(),
      );
      assert_eq!(ret, 0, "add a range: {}", message(ret));
    }
    args.descending = false;
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut seen: Vec<(u64, u32)> = Vec::new();
    loop {
      let mut more = false;
      assert_eq!(ic_apid_conn_next_row(conn, scan, &mut more), 0);
      if !more {
        break;
      }
      let mut len: usize = 0;
      let row = ic_apid_scan_row(conn, scan, &mut len);
      let value = get(rec, row, len, a).parse::<u64>().expect("a value");
      seen.push((value, ic_apid_scan_range_no(conn, scan)));
    }
    assert_eq!(seen.len() as u64, 2 * IC_IT_CAPI_RANGE_EACH);
    let mut at: usize = 0;
    while at < seen.len() {
      let expected = if (at as u64) < IC_IT_CAPI_RANGE_EACH {
        (2, 1)
      } else {
        (20, 3)
      };
      assert_eq!(seen[at], expected, "row {}", at);
      at += 1;
    }

    // Refusals: a number above 4095, and an order on a table scan.
    let too_big = one_column_range(4096);
    assert_eq!(
      ic_apid_conn_add_scan_range(
        conn,
        scan,
        &too_big,
        low.as_ptr(),
        low.len(),
        high.as_ptr(),
        high.len(),
      ),
      IC_ERROR_BAD_RANGE
    );
    let mut table_scan: IcScanId = 0;
    assert_eq!(ic_apid_scan_create(conn, table, rec, &mut table_scan), 0);
    assert_eq!(
      ic_apid_conn_start_scan(conn, table_scan, &args),
      IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(
      ic_apid_conn_add_scan_range(
        conn,
        table_scan,
        &range,
        low.as_ptr(),
        low.len(),
        high.as_ptr(),
        high.len(),
      ),
      IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(ic_apid_scan_free(conn, table_scan), 0);
    assert_eq!(ic_apid_scan_free(conn, scan), 0);

    // Through an executor: a shape over the index, the range added to
    // the reader, the run merged by the reader.
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let options = options.assume_init();
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    let ret = ic_apid_executor_start(global, &options, &mut executor);
    assert_eq!(ret, 0, "start: {}", message(ret));
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut shape: *mut IcScanShape = std::ptr::null_mut();
    let ret = ic_scan_shape_create_index(index, key_rec, rec, &mut shape);
    assert_eq!(ret, 0, "shape: {}", message(ret));
    let mut reader: *mut IcScanReader = std::ptr::null_mut();
    assert_eq!(ic_scan_reader_create(shape, &mut reader), 0);
    for descending in [false, true] {
      let ret = ic_scan_reader_add_range(
        reader,
        &range,
        low.as_ptr(),
        low.len(),
        high.as_ptr(),
        high.len(),
      );
      assert_eq!(ret, 0, "add a range: {}", message(ret));
      args.descending = descending;
      let ret = ic_apid_submitter_scan(submitter, reader, &args);
      assert_eq!(ret, 0, "scan: {}", message(ret));
      let mut values: Vec<u64> = Vec::new();
      loop {
        let mut more = false;
        let ret = ic_scan_reader_next_row(reader, &mut more);
        assert_eq!(ret, 0, "next row: {}", message(ret));
        if !more {
          break;
        }
        let mut len: usize = 0;
        let row = ic_scan_reader_row(reader, &mut len);
        values.push(get(rec, row, len, a).parse::<u64>().expect("a value"));
        assert_eq!(ic_scan_reader_range_no(reader), 0);
      }
      assert_eq!(values.len() as u64, 5 * IC_IT_CAPI_RANGE_EACH);
      assert!(in_order(&values, descending), "{:?}", values);
      assert_eq!(ic_scan_reader_error(reader), 0);
    }
    // A shape over the table takes no range.
    let mut table_shape: *mut IcScanShape = std::ptr::null_mut();
    assert_eq!(ic_scan_shape_create(table, rec, &mut table_shape), 0);
    let mut table_reader: *mut IcScanReader = std::ptr::null_mut();
    assert_eq!(ic_scan_reader_create(table_shape, &mut table_reader), 0);
    assert_eq!(
      ic_scan_reader_add_range(
        table_reader,
        &range,
        low.as_ptr(),
        low.len(),
        high.as_ptr(),
        high.len(),
      ),
      IC_ERROR_NOT_SUPPORTED
    );

    ic_scan_reader_free(table_reader);
    ic_scan_shape_free(table_shape);
    ic_scan_reader_free(reader);
    ic_scan_shape_free(shape);
    ic_apid_submitter_free(submitter);
    ic_apid_executor_free(executor);
    ic_record_free(key_rec);
    ic_record_free(rec);
    ic_index_def_free(index);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

/// Rows in the `capi_prog` table: id 1 up, val ten times the id, cnt 0,
/// tag "tag" and the id, flags the id as bits.
const IC_IT_CAPI_PROG_ROWS: i64 = 10;

fn setup_capi_prog_table() -> Option<()> {
  let mut values: Vec<String> = Vec::new();
  let mut id: i64 = 1;
  while id <= IC_IT_CAPI_PROG_ROWS {
    values.push(format!("({}, {}, 0, 'tag{}', {})", id, id * 10, id, id));
    id += 1;
  }
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi_prog;
     CREATE TABLE {db}.capi_prog (
       id INT NOT NULL PRIMARY KEY,
       val INT,
       cnt BIGINT UNSIGNED NOT NULL,
       tag VARCHAR(8),
       flags BIT(8)
     ) ENGINE=NDB;
     INSERT INTO {db}.capi_prog VALUES {values};",
    db = IC_IT_DB,
    values = values.join(",")
  ))?;
  Some(())
}

#[test]
fn c_api_programs_filter_scans_guard_updates_and_count() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_prog_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi_prog");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let id = field(table, "id");
    let val = field(table, "val");
    let cnt = field(table, "cnt");
    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, std::ptr::null(), 0, &mut rec),
      0
    );
    let mut key_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &id, 1, &mut key_rec), 0);

    // WHERE val > input 0, on a scan.
    let mut builder: *mut IcProgramBuilder = std::ptr::null_mut();
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let low = ic_program_input(builder, 0);
    let above = ic_program_compare(builder, IC_CMP_GT, column, low);
    assert_ne!(above, IC_PROGRAM_NONE);
    let mut filter: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish(builder, above, &mut filter);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert!(!ic_program_writes(filter));
    assert_eq!(ic_program_inputs(filter), 1);
    // An unknown comparison makes nothing the finish takes.
    let none = ic_program_compare(builder, 99, column, low);
    assert_eq!(none, IC_PROGRAM_NONE);
    let mut refused: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish(builder, none, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_program_builder_free(builder);

    let mut scan: IcScanId = 0;
    assert_eq!(ic_apid_scan_create(conn, table, rec, &mut scan), 0);
    assert_eq!(ic_apid_conn_set_scan_program(conn, scan, filter), 0);
    assert_eq!(ic_apid_conn_set_scan_input(conn, scan, 0, 45), 0);
    assert_eq!(
      ic_apid_conn_set_scan_input(conn, scan, 16, 1),
      IC_ERROR_BAD_PROGRAM
    );
    let mut args = std::mem::MaybeUninit::<IcScanArgs>::uninit();
    ic_scan_args_init(args.as_mut_ptr(), std::mem::size_of::<IcScanArgs>());
    let args = args.assume_init();
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut ids: Vec<i64> = Vec::new();
    let mut more = true;
    let mut len: usize = 0;
    loop {
      let ret = ic_apid_conn_next_row(conn, scan, &mut more);
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      let row = ic_apid_scan_row(conn, scan, &mut len);
      ids.push(get(rec, row, len, id).parse().expect("an id"));
    }
    ids.sort();
    assert_eq!(ids, [5, 6, 7, 8, 9, 10], "val above 45");

    // WHERE tag LIKE 'tag1%', as a condition; and WHERE tag NOT LIKE
    // 'tag1%', by instructions that jump to the ACCEPT.
    let tag = field(table, "tag");
    let pattern = b"tag1%";
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, tag);
    let like =
      ic_program_like(builder, column, pattern.as_ptr(), pattern.len());
    assert_ne!(like, IC_PROGRAM_NONE);
    let mut matched: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish(builder, like, &mut matched);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(
      ic_program_like(builder, column, std::ptr::null(), 0),
      IC_PROGRAM_NONE
    );
    // No pattern, and a column of integers, fail the finish.
    let empty = ic_program_not_like(builder, column, pattern.as_ptr(), 0);
    let ret = ic_program_builder_finish(builder, empty, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    let number = ic_program_column(builder, val);
    let none =
      ic_program_not_like(builder, number, pattern.as_ptr(), pattern.len());
    let ret = ic_program_builder_finish(builder, none, &mut refused);
    assert_eq!(ret, IC_ERROR_NOT_SUPPORTED);
    ic_program_builder_free(builder);
    let mut steps: *mut IcInstructionBuilder = std::ptr::null_mut();
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let yes = ic_instructions_label(steps);
    let ret = ic_instructions_jump_if_not_like(
      steps,
      tag,
      pattern.as_ptr(),
      pattern.len(),
      yes,
    );
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_refuse(steps), 0);
    assert_eq!(ic_instructions_place(steps, yes), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut unmatched: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut unmatched);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(
      ic_instructions_jump_if_like(steps, tag, std::ptr::null(), 0, yes),
      IC_ERROR_NULL_POINTER
    );
    ic_instructions_free(steps);
    let others: Vec<i64> = (2..=9).collect();
    for (program, expect) in [(matched, vec![1, 10]), (unmatched, others)] {
      assert_eq!(ic_apid_conn_set_scan_program(conn, scan, program), 0);
      assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
      let mut ids: Vec<i64> = Vec::new();
      loop {
        let ret = ic_apid_conn_next_row(conn, scan, &mut more);
        assert_eq!(ret, 0, "next row: {}", message(ret));
        if !more {
          break;
        }
        let row = ic_apid_scan_row(conn, scan, &mut len);
        ids.push(get(rec, row, len, id).parse().expect("an id"));
      }
      ids.sort();
      assert_eq!(ids, expect, "tag like tag1%");
    }
    assert_eq!(ic_apid_conn_set_scan_program(conn, scan, filter), 0);
    ic_program_free(unmatched);
    ic_program_free(matched);

    // Columns compared by instructions: a tag that is not NULL, a val
    // that holds a value, id < val, and tag >= 'tag3' as characters
    // compare, which 'tag1', 'tag10' and 'tag2' are not.
    let row_size = ic_record_row_size(rec) as usize;
    let mut three = vec![0u8; row_size];
    put(rec, three.as_mut_ptr(), row_size, &[(tag, "tag3")]);
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let yes = ic_instructions_label(steps);
    let no = ic_instructions_label(steps);
    let held = ic_instructions_label(steps);
    assert_eq!(ic_instructions_jump_if_column_null(steps, tag, no), 0);
    assert_eq!(ic_instructions_jump_if_column_value(steps, val, held), 0);
    assert_eq!(ic_instructions_refuse(steps), 0);
    assert_eq!(ic_instructions_place(steps, held), 0);
    let ret = ic_instructions_jump_if_columns(steps, IC_CMP_GE, id, val, no);
    assert_eq!(ret, 0);
    let ret = ic_instructions_jump_if_column(
      steps,
      IC_CMP_GE,
      tag,
      rec,
      three.as_ptr(),
      row_size,
      yes,
    );
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_place(steps, no), 0);
    assert_eq!(ic_instructions_refuse(steps), 0);
    assert_eq!(ic_instructions_place(steps, yes), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut compared: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut compared);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(
      ic_instructions_jump_if_column(
        steps,
        IC_CMP_GE,
        tag,
        std::ptr::null(),
        three.as_ptr(),
        row_size,
        yes
      ),
      IC_ERROR_NULL_POINTER
    );
    // An unknown comparison, and columns of two types, fail the finish.
    for unknown in [true, false] {
      let ret = if unknown {
        ic_instructions_jump_if_columns(steps, 99, id, val, yes)
      } else {
        ic_instructions_jump_if_columns(steps, IC_CMP_EQ, tag, val, yes)
      };
      assert_eq!(ret, 0);
      assert_eq!(ic_instructions_accept(steps), 0);
      let ret = ic_instructions_finish(steps, &mut refused);
      assert_ne!(ret, 0, "unknown {}", unknown);
      ic_instructions_free(steps);
      assert_eq!(ic_instructions_create(table, &mut steps), 0);
    }
    ic_instructions_free(steps);
    assert_eq!(ic_apid_conn_set_scan_program(conn, scan, compared), 0);
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut ids: Vec<i64> = Vec::new();
    loop {
      let ret = ic_apid_conn_next_row(conn, scan, &mut more);
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      let row = ic_apid_scan_row(conn, scan, &mut len);
      ids.push(get(rec, row, len, id).parse().expect("an id"));
    }
    ids.sort();
    assert_eq!(ids, [3, 4, 5, 6, 7, 8, 9], "tag from tag3 on");

    // The bits of flags, a BIT(8) that holds the id, against row 3's
    // as a mask: both of its bits as a condition, which ids 3 and 7
    // have, and neither by an instruction, which ids 4 and 8 have.
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut mask: Vec<u8> = Vec::new();
    loop {
      let ret = ic_apid_conn_next_row(conn, scan, &mut more);
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      let row = ic_apid_scan_row(conn, scan, &mut len);
      if get(rec, row, len, id) == "3" {
        mask = std::slice::from_raw_parts(row, len).to_vec();
      }
    }
    assert_eq!(mask.len(), row_size);
    let flags = field(table, "flags");
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, flags);
    let both =
      ic_program_constant(builder, rec, mask.as_ptr(), mask.len(), flags);
    let all = ic_program_bit_test(builder, IC_BITS_ALL_SET, column, both);
    assert_ne!(all, IC_PROGRAM_NONE);
    let mut all_set: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish(builder, all, &mut all_set);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(
      ic_program_bit_test(builder, 99, column, both),
      IC_PROGRAM_NONE
    );
    // A column that is no BIT column fails the finish.
    let number = ic_program_column(builder, val);
    let none = ic_program_bit_test(builder, IC_BITS_ANY_SET, number, both);
    let ret = ic_program_builder_finish(builder, none, &mut refused);
    assert_eq!(ret, IC_ERROR_NOT_SUPPORTED);
    ic_program_builder_free(builder);
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let yes = ic_instructions_label(steps);
    let ret = ic_instructions_jump_if_bits(
      steps,
      IC_BITS_NONE_SET,
      flags,
      rec,
      mask.as_ptr(),
      mask.len(),
      yes,
    );
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_refuse(steps), 0);
    assert_eq!(ic_instructions_place(steps, yes), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut none_set: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut none_set);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(
      ic_instructions_jump_if_bits(
        steps,
        IC_BITS_NONE_SET,
        flags,
        std::ptr::null(),
        mask.as_ptr(),
        mask.len(),
        yes
      ),
      IC_ERROR_NULL_POINTER
    );
    ic_instructions_free(steps);
    for (program, expect) in [(all_set, [3i64, 7]), (none_set, [4, 8])] {
      assert_eq!(ic_apid_conn_set_scan_program(conn, scan, program), 0);
      assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
      let mut ids: Vec<i64> = Vec::new();
      loop {
        let ret = ic_apid_conn_next_row(conn, scan, &mut more);
        assert_eq!(ret, 0, "next row: {}", message(ret));
        if !more {
          break;
        }
        let row = ic_apid_scan_row(conn, scan, &mut len);
        ids.push(get(rec, row, len, id).parse().expect("an id"));
      }
      ids.sort();
      assert_eq!(ids, expect, "the bits of flags");
    }
    ic_program_free(none_set);
    ic_program_free(all_set);

    // A fragment's last row. Each fragment returns the first row it
    // meets whose id is 5 or above and no row after it, by a condition
    // to stop after and by an instruction; a row below 5 passes.
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, id);
    let five = ic_program_integer(builder, 5);
    let from_five = ic_program_compare(builder, IC_CMP_GE, column, five);
    assert_eq!(ic_program_stop_after(builder, from_five), 0);
    let mut stop_after: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut stop_after);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert!(ic_program_stops(stop_after));
    // A second condition to stop after fails the finish.
    assert_eq!(ic_program_stop_after(builder, from_five), 0);
    let ret = ic_program_builder_finish_no_condition(builder, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_program_builder_free(builder);
    assert_eq!(
      ic_program_stop_after(std::ptr::null_mut(), from_five),
      IC_ERROR_NULL_POINTER
    );
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let last = ic_instructions_label(steps);
    assert_eq!(ic_instructions_read_column(steps, 0, id), 0);
    let ret = ic_instructions_jump_if_integer(steps, IC_CMP_GE, 0, 5, last);
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    assert_eq!(ic_instructions_place(steps, last), 0);
    assert_eq!(ic_instructions_accept_last(steps), 0);
    let mut accept_last: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut accept_last);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert!(ic_program_stops(accept_last));
    assert!(!ic_program_stops(filter));
    assert!(!ic_program_stops(std::ptr::null()));
    ic_instructions_free(steps);
    assert_eq!(
      ic_instructions_accept_last(std::ptr::null_mut()),
      IC_ERROR_NULL_POINTER
    );
    let fragments: usize = mysql(&format!(
      "SELECT COUNT(*) FROM information_schema.partitions
       WHERE table_schema = '{}' AND table_name = 'capi_prog'",
      IC_IT_DB
    ))
    .expect("the partitions")
    .trim()
    .parse()
    .expect("a count");
    for program in [stop_after, accept_last] {
      assert_eq!(ic_apid_conn_set_scan_program(conn, scan, program), 0);
      assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
      let mut lasts = 0;
      let mut rows = 0;
      loop {
        let ret = ic_apid_conn_next_row(conn, scan, &mut more);
        assert_eq!(ret, 0, "next row: {}", message(ret));
        if !more {
          break;
        }
        let row = ic_apid_scan_row(conn, scan, &mut len);
        let found: i64 = get(rec, row, len, id).parse().expect("an id");
        rows += 1;
        if found >= 5 {
          lasts += 1;
        }
      }
      // At least the one that stopped a fragment, and no more than
      // one for each fragment.
      assert!(lasts >= 1, "a last row: {} of {}", lasts, rows);
      assert!(lasts <= fragments, "{} last rows", lasts);
    }
    ic_program_free(accept_last);
    ic_program_free(stop_after);

    // Outputs, for each row of a scan: output 1 = val + 5 for the rows
    // whose id is 5 or above, by instructions.
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let pass = ic_instructions_label(steps);
    assert_eq!(ic_instructions_read_column(steps, 0, id), 0);
    let ret = ic_instructions_jump_if_integer(steps, IC_CMP_GE, 0, 5, pass);
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_refuse(steps), 0);
    assert_eq!(ic_instructions_place(steps, pass), 0);
    assert_eq!(ic_instructions_read_column(steps, 1, val), 0);
    assert_eq!(ic_instructions_add_integer(steps, 2, 1, 5), 0);
    assert_eq!(ic_instructions_write_output(steps, 1, 2), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut gives: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut gives);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(ic_program_outputs(gives), 0b10);
    // An output that is none fails the finish.
    assert_eq!(ic_instructions_write_output(steps, 16, 2), 0);
    let ret = ic_instructions_finish(steps, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_instructions_free(steps);
    assert_eq!(ic_apid_conn_set_scan_program(conn, scan, gives), 0);
    assert_eq!(ic_apid_conn_start_scan(conn, scan, &args), 0);
    let mut given: i64 = -1;
    assert!(!ic_apid_scan_output(conn, scan, 1, &mut given));
    let mut ids: Vec<i64> = Vec::new();
    loop {
      let ret = ic_apid_conn_next_row(conn, scan, &mut more);
      assert_eq!(ret, 0, "next row: {}", message(ret));
      if !more {
        break;
      }
      let row = ic_apid_scan_row(conn, scan, &mut len);
      let found: i64 = get(rec, row, len, id).parse().expect("an id");
      let held: i64 = get(rec, row, len, val).parse().expect("a val");
      assert!(ic_apid_scan_output(conn, scan, 1, &mut given));
      assert_eq!(given, held + 5, "id {}", found);
      assert!(!ic_apid_scan_output(conn, scan, 0, &mut given));
      assert!(ic_apid_scan_output(conn, scan, 1, std::ptr::null_mut()));
      ids.push(found);
    }
    ids.sort();
    let mut expect: Vec<i64> = Vec::new();
    let found = mysql(&format!(
      "SELECT id FROM {}.capi_prog WHERE id >= 5 ORDER BY id",
      IC_IT_DB
    ))
    .expect("the ids");
    for text in found.split_whitespace() {
      expect.push(text.parse().expect("an id"));
    }
    assert!(expect.len() >= 5);
    assert_eq!(ids, expect, "the rows with outputs");
    ic_program_free(gives);
    assert_eq!(ic_apid_conn_set_scan_program(conn, scan, filter), 0);
    ic_program_free(compared);

    // WHERE val < input 0, val = val + 1, on an update of row 3.
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let high = ic_program_input(builder, 0);
    let below = ic_program_compare(builder, IC_CMP_LT, column, high);
    let one = ic_program_integer(builder, 1);
    let sum = ic_program_add(builder, column, one);
    assert_eq!(ic_program_assign(builder, val, sum), 0);
    // Output 2 = the val the row had.
    assert_eq!(ic_program_output(builder, 2, column), 0);
    let mut guard: *mut IcProgram = std::ptr::null_mut();
    assert_eq!(ic_program_builder_finish(builder, below, &mut guard), 0);
    assert!(ic_program_writes(guard));
    assert_eq!(ic_program_outputs(guard), 0b100);
    assert_eq!(ic_program_outputs(std::ptr::null()), 0);
    ic_program_builder_free(builder);
    let mut query: IcQueryId = 0;
    assert_eq!(
      ic_apid_query_create(conn, table, key_rec, key_rec, &mut query),
      0
    );
    assert_eq!(ic_apid_query_set_program(conn, query, guard), 0);
    let key = ic_apid_query_key_row(conn, query, &mut len);
    put(key_rec, key, len, &[(id, "3")]);
    let mut write = std::mem::MaybeUninit::<IcWriteKeyArgs>::uninit();
    ic_write_key_args_init(
      write.as_mut_ptr(),
      std::mem::size_of::<IcWriteKeyArgs>(),
    );
    let mut write = write.assume_init();
    write.kind = IC_WRITE_KIND_UPDATE;
    // Row 3's val is 30: below 20 it is not, below 40 it is.
    for (limit, error, state, after) in [
      (
        20,
        IC_NDB_ERROR_CONDITION,
        IC_COMMIT_STATE_ROLLED_BACK,
        "30",
      ),
      (40, 0, IC_COMMIT_STATE_COMMITTED, "31"),
    ] {
      assert_eq!(ic_apid_query_set_input(conn, query, 0, limit), 0);
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      assert_eq!(finish(conn, trans), state, "below {}", limit);
      let seen = [
        ic_apid_query_error(conn, query),
        ic_apid_transaction_error(conn, trans),
      ];
      assert!(seen.contains(&error), "below {}: {:?}", limit, seen);
      // The update that passed has its output; the one refused none.
      let mut given: i64 = -1;
      let has = ic_apid_query_output(conn, query, 2, &mut given);
      assert_eq!(has, error == 0, "below {}", limit);
      if has {
        assert_eq!(given, 30);
      }
      assert!(!ic_apid_query_output(conn, query, 3, &mut given));
      assert!(!ic_apid_query_output(conn, query, 16, &mut given));
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      let seen_sql = mysql(&format!(
        "SELECT val FROM {}.capi_prog WHERE id = 3",
        IC_IT_DB
      ));
      assert_eq!(seen_sql, Some(after.to_string()), "below {}", limit);
    }

    // Checks, with codes of the application's own: unless val < input 0
    // refuse with 6001, unless val > input 1 with 6002; val = val + 1.
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let high = ic_program_input(builder, 0);
    let low = ic_program_input(builder, 1);
    let below = ic_program_compare(builder, IC_CMP_LT, column, high);
    let above = ic_program_compare(builder, IC_CMP_GT, column, low);
    assert_eq!(ic_program_refuse_unless(builder, below, 6001), 0);
    assert_eq!(ic_program_refuse_unless(builder, above, 6002), 0);
    // A check the other way round, which no row gets to: one with a
    // val below input 1 has missed the check before.
    let under = ic_program_compare(builder, IC_CMP_LT, column, low);
    assert_eq!(ic_program_refuse_if(builder, under, 6003), 0);
    let one = ic_program_integer(builder, 1);
    let sum = ic_program_add(builder, column, one);
    assert_eq!(ic_program_assign(builder, val, sum), 0);
    let mut checks: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut checks);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    // A code that is not the application's fails the finish, and a null
    // builder takes no check.
    assert_eq!(
      ic_program_refuse_unless(builder, below, IC_NDB_ERROR_CONDITION as u32),
      0
    );
    let ret = ic_program_builder_finish_no_condition(builder, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    assert_eq!(
      ic_program_refuse_unless(std::ptr::null_mut(), below, 6001),
      IC_ERROR_NULL_POINTER
    );
    assert_eq!(
      ic_program_refuse_if(std::ptr::null_mut(), below, 6001),
      IC_ERROR_NULL_POINTER
    );
    ic_program_builder_free(builder);
    // A scan refuses the program, and keeps its filter.
    assert_eq!(
      ic_apid_conn_set_scan_program(conn, scan, checks),
      IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(ic_apid_query_set_program(conn, query, checks), 0);
    // Row 3's val is 31. Where the update aborts on error its
    // transaction rolls back and says the code of the first check
    // missed; where it ignores errors it fails alone with that code.
    for (high, low, ignore, error, state, after) in [
      (20, 0, false, 6001, IC_COMMIT_STATE_ROLLED_BACK, "31"),
      (40, 35, false, 6002, IC_COMMIT_STATE_ROLLED_BACK, "31"),
      (20, 35, false, 6001, IC_COMMIT_STATE_ROLLED_BACK, "31"),
      (20, 0, true, 6001, IC_COMMIT_STATE_COMMITTED, "31"),
      (40, 35, true, 6002, IC_COMMIT_STATE_COMMITTED, "31"),
      (40, 0, false, 0, IC_COMMIT_STATE_COMMITTED, "32"),
    ] {
      let what = format!("below {}, above {}, ignore {}", high, low, ignore);
      assert_eq!(ic_apid_query_set_input(conn, query, 0, high), 0);
      assert_eq!(ic_apid_query_set_input(conn, query, 1, low), 0);
      write.abort_option = if ignore {
        IC_IGNORE_ERROR
      } else {
        IC_ABORT_DEFAULT
      };
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      assert_eq!(finish(conn, trans), state, "{}", what);
      let query_error = ic_apid_query_error(conn, query);
      let seen = [query_error, ic_apid_transaction_error(conn, trans)];
      assert!(seen.contains(&error), "{}: {:?}", what, seen);
      if ignore {
        assert_eq!(query_error, error, "{}", what);
      }
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      let seen_sql = mysql(&format!(
        "SELECT val FROM {}.capi_prog WHERE id = 3",
        IC_IT_DB
      ));
      assert_eq!(seen_sql, Some(after.to_string()), "{}", what);
    }

    // The first code of the application's own is 6000, the first of
    // the range NDB keeps for applications: a check may refuse with it,
    // and the update fails with it. The library's own code for a missed
    // condition is outside that range.
    assert_eq!(IC_NDB_ERROR_OWN_FIRST, 6000);
    assert_eq!(IC_NDB_ERROR_CONDITION, 7500);
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let high = ic_program_input(builder, 0);
    let below = ic_program_compare(builder, IC_CMP_LT, column, high);
    assert_eq!(
      ic_program_refuse_unless(builder, below, IC_NDB_ERROR_OWN_FIRST as u32),
      0
    );
    let mut first: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut first);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    ic_program_builder_free(builder);
    assert_eq!(ic_apid_query_set_program(conn, query, first), 0);
    assert_eq!(ic_apid_query_set_input(conn, query, 0, 20), 0);
    for (option, state) in [
      (IC_IGNORE_ERROR, IC_COMMIT_STATE_COMMITTED),
      (IC_ABORT_DEFAULT, IC_COMMIT_STATE_ROLLED_BACK),
    ] {
      write.abort_option = option;
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      assert_eq!(finish(conn, trans), state, "option {}", option);
      let query_error = ic_apid_query_error(conn, query);
      let seen = [query_error, ic_apid_transaction_error(conn, trans)];
      assert!(seen.contains(&6000), "option {}: {:?}", option, seen);
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
    }
    assert_eq!(ic_apid_query_set_program(conn, query, checks), 0);
    ic_program_free(first);
    // A program written an instruction at a time, with a loop: val is
    // added 1 to input 0 times, and a negative count refused with 6001.
    let mut steps: *mut IcInstructionBuilder = std::ptr::null_mut();
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let again = ic_instructions_label(steps);
    let done = ic_instructions_label(steps);
    let negative = ic_instructions_label(steps);
    assert_eq!(ic_instructions_read_column(steps, 0, val), 0);
    assert_eq!(ic_instructions_read_input(steps, 1, 0), 0);
    assert_eq!(ic_instructions_set_integer(steps, 2, 0), 0);
    assert_eq!(ic_instructions_jump_if(steps, IC_CMP_LT, 1, 2, negative), 0);
    assert_eq!(ic_instructions_place(steps, again), 0);
    assert_eq!(ic_instructions_jump_if(steps, IC_CMP_GE, 2, 1, done), 0);
    assert_eq!(ic_instructions_add_integer(steps, 0, 0, 1), 0);
    assert_eq!(ic_instructions_add_integer(steps, 2, 2, 1), 0);
    assert_eq!(ic_instructions_jump(steps, again), 0);
    assert_eq!(ic_instructions_place(steps, done), 0);
    assert_eq!(ic_instructions_write_column(steps, val, 0), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    assert_eq!(ic_instructions_place(steps, negative), 0);
    assert_eq!(ic_instructions_refuse_with(steps, 6001), 0);
    let mut looped: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut looped);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert!(ic_program_writes(looped));
    assert_eq!(ic_program_inputs(looped), 1);
    // An unknown comparison fails the finish; a null builder takes
    // nothing and gives no label.
    assert_eq!(ic_instructions_jump_if(steps, 99, 1, 2, done), 0);
    let ret = ic_instructions_finish(steps, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_instructions_free(steps);
    let none: *mut IcInstructionBuilder = std::ptr::null_mut();
    assert_eq!(ic_instructions_accept(none), IC_ERROR_NULL_POINTER);
    assert_eq!(ic_instructions_label(none), IC_PROGRAM_NONE);
    assert_eq!(
      ic_instructions_finish(none, &mut refused),
      IC_ERROR_NULL_POINTER
    );
    ic_instructions_free(none);
    // It has a code of its own: a scan refuses it.
    assert_eq!(
      ic_apid_conn_set_scan_program(conn, scan, looped),
      IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(ic_apid_query_set_program(conn, query, looped), 0);
    // Row 3's val is 32: five turns make it 37, a negative count is
    // refused with the program's code, and a hundred thousand turns
    // are more than the data node runs.
    write.abort_option = IC_ABORT_DEFAULT;
    for (turns, error, state, after) in [
      (5, 0, IC_COMMIT_STATE_COMMITTED, "37"),
      (-1, 6001, IC_COMMIT_STATE_ROLLED_BACK, "37"),
      (
        100_000,
        IC_NDB_ERROR_PROGRAM_TOO_LONG,
        IC_COMMIT_STATE_ROLLED_BACK,
        "37",
      ),
      (0, 0, IC_COMMIT_STATE_COMMITTED, "37"),
    ] {
      assert_eq!(ic_apid_query_set_input(conn, query, 0, turns), 0);
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      assert_eq!(finish(conn, trans), state, "{} turns", turns);
      let seen = [
        ic_apid_query_error(conn, query),
        ic_apid_transaction_error(conn, trans),
      ];
      assert!(seen.contains(&error), "{} turns: {:?}", turns, seen);
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      let seen_sql = mysql(&format!(
        "SELECT val FROM {}.capi_prog WHERE id = 3",
        IC_IT_DB
      ));
      assert_eq!(seen_sql, Some(after.to_string()), "{} turns", turns);
    }
    // Bitwise values: val = ((val XOR input 0) AND 0xFF) OR (1 << 9),
    // with every bit inverted twice over. Row 3's val is 37.
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let with = ic_program_input(builder, 0);
    let mixed = ic_program_bit_xor(builder, column, with);
    let byte = ic_program_integer(builder, 0xFF);
    let low = ic_program_bit_and(builder, mixed, byte);
    let one = ic_program_integer(builder, 1);
    let nine = ic_program_integer(builder, 9);
    let high = ic_program_shift_left(builder, one, nine);
    let both = ic_program_bit_or(builder, low, high);
    let inverted = ic_program_bit_not(builder, both);
    let back = ic_program_bit_not(builder, inverted);
    let two = ic_program_integer(builder, 2);
    let halved = ic_program_shift_right(builder, back, two);
    assert_ne!(halved, IC_PROGRAM_NONE);
    assert_eq!(ic_program_assign(builder, val, halved), 0);
    let mut bits: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut bits);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(
      ic_program_bit_and(std::ptr::null_mut(), column, with),
      IC_PROGRAM_NONE
    );
    ic_program_builder_free(builder);
    // The same with instructions, on registers: val = (val AND 0xF0)
    // shifted right by 4, XOR 1, OR input 0 shifted left by 8.
    let mut steps: *mut IcInstructionBuilder = std::ptr::null_mut();
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    assert_eq!(ic_instructions_read_column(steps, 0, val), 0);
    assert_eq!(ic_instructions_bit_and_integer(steps, 0, 0, 0xF0), 0);
    assert_eq!(ic_instructions_shift_right_integer(steps, 0, 0, 4), 0);
    assert_eq!(ic_instructions_bit_xor_integer(steps, 0, 0, 1), 0);
    assert_eq!(ic_instructions_read_input(steps, 1, 0), 0);
    assert_eq!(ic_instructions_set_integer(steps, 2, 8), 0);
    assert_eq!(ic_instructions_shift_left(steps, 1, 1, 2), 0);
    assert_eq!(ic_instructions_bit_or(steps, 0, 0, 1), 0);
    assert_eq!(ic_instructions_bit_not(steps, 3, 0), 0);
    assert_eq!(ic_instructions_bit_not(steps, 3, 3), 0);
    assert_eq!(ic_instructions_bit_and(steps, 0, 0, 3), 0);
    assert_eq!(ic_instructions_bit_xor(steps, 3, 3, 3), 0);
    assert_eq!(ic_instructions_bit_or_integer(steps, 3, 3, 0), 0);
    assert_eq!(ic_instructions_shift_left_integer(steps, 3, 3, 1), 0);
    assert_eq!(ic_instructions_shift_right(steps, 3, 3, 2), 0);
    assert_eq!(ic_instructions_write_column(steps, val, 0), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut bit_steps: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut bit_steps);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    // A shift by 64 bits fails the finish.
    assert_eq!(ic_instructions_shift_left_integer(steps, 0, 0, 64), 0);
    let ret = ic_instructions_finish(steps, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_instructions_free(steps);
    // 37 XOR 6 is 35, with bit 9 it is 547, and shifted right 136;
    // then 0x80 of 136 shifted is 8, XOR 1 is 9, with 3 << 8 it is 777.
    for (program, with, after) in [(bits, 6, "136"), (bit_steps, 3, "777")] {
      assert_eq!(ic_apid_query_set_program(conn, query, program), 0);
      assert_eq!(ic_apid_query_set_input(conn, query, 0, with), 0);
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      assert_eq!(finish(conn, trans), IC_COMMIT_STATE_COMMITTED);
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      let seen_sql = mysql(&format!(
        "SELECT val FROM {}.capi_prog WHERE id = 3",
        IC_IT_DB
      ));
      assert_eq!(seen_sql, Some(after.to_string()));
    }
    // Arithmetic: val = ((val × input 0) ÷ 7) with what is over of
    // val ÷ 10 added. Row 3's val is 777 now.
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let with = ic_program_input(builder, 0);
    let product = ic_program_multiply(builder, column, with);
    let seven = ic_program_integer(builder, 7);
    let share = ic_program_divide(builder, product, seven);
    let ten = ic_program_integer(builder, 10);
    let over = ic_program_remainder(builder, column, ten);
    let sum = ic_program_add(builder, share, over);
    assert_ne!(sum, IC_PROGRAM_NONE);
    assert_eq!(ic_program_assign(builder, val, sum), 0);
    let mut math: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut math);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert_eq!(
      ic_program_multiply(std::ptr::null_mut(), column, with),
      IC_PROGRAM_NONE
    );
    ic_program_builder_free(builder);
    // A division by an integer of 0 fails the finish.
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let zero = ic_program_integer(builder, 0);
    let none = ic_program_divide(builder, column, zero);
    assert_eq!(ic_program_assign(builder, val, none), 0);
    let ret = ic_program_builder_finish_no_condition(builder, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_program_builder_free(builder);
    // The same with instructions, on registers: val = (val × 3) ÷ 2,
    // with what is over of val ÷ input 0 added, and then what is over
    // of all that ÷ 1000, × input 0, ÷ input 0.
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    assert_eq!(ic_instructions_read_column(steps, 0, val), 0);
    assert_eq!(ic_instructions_read_input(steps, 1, 0), 0);
    assert_eq!(ic_instructions_multiply_integer(steps, 2, 0, 3), 0);
    assert_eq!(ic_instructions_divide_integer(steps, 2, 2, 2), 0);
    assert_eq!(ic_instructions_remainder(steps, 3, 0, 1), 0);
    assert_eq!(ic_instructions_add(steps, 2, 2, 3), 0);
    assert_eq!(ic_instructions_remainder_integer(steps, 2, 2, 1000), 0);
    assert_eq!(ic_instructions_multiply(steps, 2, 2, 1), 0);
    assert_eq!(ic_instructions_divide(steps, 2, 2, 1), 0);
    assert_eq!(ic_instructions_write_column(steps, val, 2), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut math_steps: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut math_steps);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    // A division by 0 in the instruction fails the finish.
    assert_eq!(ic_instructions_divide_integer(steps, 0, 0, 0), 0);
    let ret = ic_instructions_finish(steps, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_instructions_free(steps);
    // 777 × 5 ÷ 7 is 555, and 7 over makes 562; then 562 × 3 ÷ 2 is
    // 843, and 562 over 9 is 4, which makes 847.
    for (program, with, after) in [(math, 5, "562"), (math_steps, 9, "847")] {
      assert_eq!(ic_apid_query_set_program(conn, query, program), 0);
      assert_eq!(ic_apid_query_set_input(conn, query, 0, with), 0);
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      assert_eq!(finish(conn, trans), IC_COMMIT_STATE_COMMITTED);
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      let seen_sql = mysql(&format!(
        "SELECT val FROM {}.capi_prog WHERE id = 3",
        IC_IT_DB
      ));
      assert_eq!(seen_sql, Some(after.to_string()));
    }
    // Memory, by instructions. Row 3's tag is tag3, kept as a length
    // byte and four characters, which a read puts 4 bytes after its
    // place: the 3 is at 8. It is copied, stored and loaded again, and
    // with the tag's size, 5, written into val as four bytes; then !?
    // is appended to the tag.
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let yes = ic_instructions_label(steps);
    assert_eq!(ic_instructions_set_integer(steps, 0, 0), 0);
    assert_eq!(ic_instructions_read_column_to_memory(steps, tag, 0, 1), 0);
    assert_eq!(ic_instructions_load(steps, IC_MEMORY_U8, 2, 8), 0);
    let ret = ic_instructions_jump_if_integer(steps, IC_CMP_GT, 2, 50, yes);
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_refuse(steps), 0);
    assert_eq!(ic_instructions_place(steps, yes), 0);
    assert_eq!(ic_instructions_copy(steps, 3, 2), 0);
    assert_eq!(ic_instructions_store(steps, IC_MEMORY_U8, 100, 3), 0);
    assert_eq!(ic_instructions_set_integer(steps, 4, 100), 0);
    assert_eq!(ic_instructions_load_at(steps, IC_MEMORY_U8, 5, 4), 0);
    assert_eq!(ic_instructions_store_at(steps, IC_MEMORY_U8, 4, 5), 0);
    assert_eq!(ic_instructions_store_register(steps, 104, 1), 0);
    assert_eq!(ic_instructions_load(steps, IC_MEMORY_I64, 6, 104), 0);
    assert_eq!(ic_instructions_set_integer(steps, 4, 112), 0);
    assert_eq!(ic_instructions_store_size(steps, 4, 6), 0);
    assert_eq!(ic_instructions_load_size(steps, 6, 4), 0);
    assert_eq!(ic_instructions_set_integer(steps, 7, 2), 0);
    assert_eq!(ic_instructions_zero_memory(steps, 4, 7), 0);
    // 51 and 5 are 56: one byte of val, the others zeroed.
    assert_eq!(ic_instructions_add(steps, 5, 5, 6), 0);
    assert_eq!(ic_instructions_set_integer(steps, 4, 48), 0);
    assert_eq!(ic_instructions_set_integer(steps, 6, 8), 0);
    assert_eq!(ic_instructions_zero_memory(steps, 4, 6), 0);
    assert_eq!(ic_instructions_store(steps, IC_MEMORY_U8, 52, 5), 0);
    assert_eq!(ic_instructions_set_integer(steps, 6, 4), 0);
    assert_eq!(
      ic_instructions_write_column_from_memory(steps, val, 4, 6),
      0
    );
    // A part of the tag: its first two bytes.
    assert_eq!(ic_instructions_set_integer(steps, 4, 200), 0);
    assert_eq!(ic_instructions_set_integer(steps, 6, 0), 0);
    assert_eq!(ic_instructions_set_integer(steps, 7, 2), 0);
    assert_eq!(ic_instructions_read_column_part(steps, tag, 4, 6, 7, 7), 0);
    // The append: a length byte and the two characters, 8 bytes after
    // the place.
    let more = b"\x02!?";
    assert_eq!(ic_instructions_set_integer(steps, 4, 16), 0);
    assert_eq!(ic_instructions_set_integer(steps, 7, 24), 0);
    let ret =
      ic_instructions_copy_to_memory(steps, 7, 6, more.as_ptr(), more.len());
    assert_eq!(ret, 0);
    assert_eq!(
      ic_instructions_append_column_from_memory(steps, tag, 4, 6),
      0
    );
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut memory: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut memory);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    assert!(ic_program_writes(memory));
    // No bytes, an unknown width and an integer too great for the
    // instruction.
    assert_eq!(
      ic_instructions_copy_to_memory(steps, 7, 6, std::ptr::null(), 0),
      IC_ERROR_NULL_POINTER
    );
    assert_eq!(ic_instructions_load(steps, 9, 0, 0), 0);
    let ret = ic_instructions_finish(steps, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_instructions_free(steps);
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let to = ic_instructions_label(steps);
    let ret = ic_instructions_jump_if_integer(steps, IC_CMP_EQ, 0, 64, to);
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_place(steps, to), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let ret = ic_instructions_finish(steps, &mut refused);
    assert_eq!(ret, IC_ERROR_BAD_PROGRAM);
    ic_instructions_free(steps);
    // A T written over the tag's first character, which is its byte 1.
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let over = b"T";
    assert_eq!(ic_instructions_set_integer(steps, 4, 32), 0);
    assert_eq!(ic_instructions_set_integer(steps, 7, 40), 0);
    let ret =
      ic_instructions_copy_to_memory(steps, 7, 6, over.as_ptr(), over.len());
    assert_eq!(ret, 0);
    assert_eq!(ic_instructions_set_integer(steps, 7, 1), 0);
    assert_eq!(ic_instructions_write_column_part(steps, tag, 4, 6, 7), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut patch: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut patch);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    ic_instructions_free(steps);
    for (program, after) in [(memory, "56\ttag3!?"), (patch, "56\tTag3!?")] {
      assert_eq!(ic_apid_query_set_program(conn, query, program), 0);
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      let state = finish(conn, trans);
      let said = ic_apid_query_error(conn, query);
      assert_eq!(state, IC_COMMIT_STATE_COMMITTED, "{}", said);
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      let seen_sql = mysql(&format!(
        "SELECT val, tag FROM {}.capi_prog WHERE id = 3",
        IC_IT_DB
      ));
      assert_eq!(seen_sql, Some(after.to_string()));
    }
    ic_program_free(patch);
    ic_program_free(memory);
    assert_eq!(ic_apid_query_set_program(conn, query, checks), 0);
    ic_program_free(math_steps);
    ic_program_free(math);
    ic_program_free(bit_steps);
    ic_program_free(bits);
    ic_program_free(looped);

    // cnt = cnt + input 0 through an executor, cnt read back after.
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, cnt);
    let n = ic_program_input(builder, 0);
    let sum = ic_program_add(builder, column, n);
    assert_eq!(ic_program_assign(builder, cnt, sum), 0);
    let mut counter: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut counter);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    ic_program_builder_free(builder);
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let options = options.assume_init();
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_start(global, &options, &mut executor), 0);
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    // The executor's own binding of the table, and records over it; the
    // program, made over the connection's, is for the same table.
    let mut etable: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_submitter_table_bind(
      submitter,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut etable,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let mut ekey_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(etable, &id, 1, &mut ekey_rec), 0);
    let mut ecnt_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(etable, &cnt, 1, &mut ecnt_rec), 0);
    let mut plain: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(
      ic_op_shape_create(etable, ekey_rec, ekey_rec, &mut plain),
      0
    );
    let mut counting: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(ic_op_shape_with_program(plain, counter, &mut counting), 0);
    let mut reading: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(
      ic_op_shape_reading_after(counting, ecnt_rec, &mut reading),
      0
    );
    let mut request: *mut IcRequest = std::ptr::null_mut();
    assert_eq!(ic_request_create(&mut request), 0);
    let mut op: u32 = 0;
    assert_eq!(
      ic_request_add_write(request, reading, IC_WRITE_KIND_UPDATE, &mut op),
      0
    );
    let row = ic_request_key_row(request, op, &mut len);
    put(ekey_rec, row, len, &[(id, "7")]);
    let mut total: i64 = 0;
    for step in [5i64, 6, 7] {
      assert_eq!(ic_request_set_input(request, op, 0, step), 0);
      let ret = ic_apid_submitter_execute(submitter, request);
      assert_eq!(ret, 0, "count: {}", message(ret));
      assert_eq!(ic_request_op_error(request, op), 0);
      total += step;
      let after = ic_request_after_row(request, op, &mut len);
      assert!(!after.is_null());
      assert_eq!(get(ecnt_rec, after, len, cnt), total.to_string());
    }
    let seen_sql = mysql(&format!(
      "SELECT cnt FROM {}.capi_prog WHERE id = 7",
      IC_IT_DB
    ));
    assert_eq!(seen_sql, Some(total.to_string()));

    ic_request_free(request);
    ic_op_shape_free(reading);
    ic_op_shape_free(counting);
    ic_op_shape_free(plain);
    ic_record_free(ecnt_rec);
    ic_record_free(ekey_rec);
    ic_table_def_free(etable);
    ic_apid_submitter_free(submitter);
    ic_apid_executor_free(executor);
    ic_program_free(counter);
    ic_program_free(checks);
    ic_program_free(guard);
    ic_program_free(filter);
    assert_eq!(ic_apid_query_free(conn, query), 0);
    assert_eq!(ic_apid_scan_free(conn, scan), 0);
    ic_record_free(key_rec);
    ic_record_free(rec);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

// ---- a program on a write ----

/// Make and fill the `capi_wr` table: ids 1 to 5, val ten times the
/// id, and n its default 7.
fn setup_capi_wr_table() -> Option<()> {
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi_wr;
     CREATE TABLE {db}.capi_wr (
       id INT NOT NULL PRIMARY KEY, val INT, n INT NOT NULL DEFAULT 7
     ) ENGINE=NDB;
     INSERT INTO {db}.capi_wr (id, val) VALUES
       (1, 10), (2, 20), (3, 30), (4, 40), (5, 50);",
    db = IC_IT_DB
  ))?;
  Some(())
}

/// Row `id` of `capi_wr` as MySQL has it: val and n.
fn capi_wr_row(id: i64) -> Option<String> {
  mysql(&format!(
    "SELECT IFNULL(val, 'NULL'), n FROM {}.capi_wr WHERE id = {}",
    IC_IT_DB, id
  ))
}

#[test]
fn c_api_a_write_runs_its_program_on_an_insert_when_asked() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_wr_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi_wr");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let id = field(table, "id");
    let val = field(table, "val");
    let mut key_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &id, 1, &mut key_rec), 0);

    // The counter, an instruction at a time: output 0 the operation's
    // type; val = input 0 on a new row, val + input 0 on one that was
    // there.
    let mut steps: *mut IcInstructionBuilder = std::ptr::null_mut();
    assert_eq!(ic_instructions_create(table, &mut steps), 0);
    let is_new = ic_instructions_label(steps);
    assert_eq!(ic_instructions_load_op_type(steps, 0), 0);
    assert_eq!(ic_instructions_write_output(steps, 0, 0), 0);
    assert_eq!(ic_instructions_set_integer(steps, 1, IC_OP_TYPE_INSERT), 0);
    assert_eq!(ic_instructions_read_input(steps, 2, 0), 0);
    assert_eq!(ic_instructions_jump_if(steps, IC_CMP_EQ, 0, 1, is_new), 0);
    assert_eq!(ic_instructions_read_column(steps, 3, val), 0);
    assert_eq!(ic_instructions_add(steps, 2, 2, 3), 0);
    assert_eq!(ic_instructions_place(steps, is_new), 0);
    assert_eq!(ic_instructions_write_column(steps, val, 2), 0);
    assert_eq!(ic_instructions_accept(steps), 0);
    let mut counter: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_instructions_finish(steps, &mut counter);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    ic_instructions_free(steps);
    assert_eq!(
      ic_instructions_load_op_type(std::ptr::null_mut(), 0),
      IC_ERROR_NULL_POINTER
    );

    // The same by conditions.
    let mut builder: *mut IcProgramBuilder = std::ptr::null_mut();
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let column = ic_program_column(builder, val);
    let given = ic_program_input(builder, 0);
    let sum = ic_program_add(builder, column, given);
    let inserts = ic_program_inserts(builder);
    assert_ne!(inserts, IC_PROGRAM_NONE);
    let was_there = ic_program_not(builder, inserts);
    assert_eq!(ic_program_assign_if(builder, val, given, inserts), 0);
    assert_eq!(ic_program_assign_if(builder, val, sum, was_there), 0);
    let mut by_conds: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut by_conds);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    ic_program_builder_free(builder);
    assert_eq!(ic_program_inserts(std::ptr::null_mut()), IC_PROGRAM_NONE);

    // The write's only value is its key, which a write sends with its
    // values: the key record lays out both rows.
    let mut query: IcQueryId = 0;
    assert_eq!(
      ic_apid_query_create(conn, table, key_rec, key_rec, &mut query),
      0
    );
    assert_eq!(ic_apid_query_set_input(conn, query, 0, 5), 0);
    let mut write = std::mem::MaybeUninit::<IcWriteKeyArgs>::uninit();
    ic_write_key_args_init(
      write.as_mut_ptr(),
      std::mem::size_of::<IcWriteKeyArgs>(),
    );
    let mut write = write.assume_init();
    assert_eq!(write.program_on_insert, 0);
    write.kind = IC_WRITE_KIND_WRITE;
    let mut len: usize = 0;
    // Row 2 is there; rows 40 and 42 are made by their programs, and
    // row 41 without its program, which is not asked to run there.
    for (program, row, on_insert, output, after) in [
      (counter, 2, 1, Some(IC_OP_TYPE_UPDATE), "25\t7"),
      (counter, 40, 1, Some(IC_OP_TYPE_INSERT), "5\t7"),
      (counter, 40, 1, Some(IC_OP_TYPE_UPDATE), "10\t7"),
      (counter, 41, 0, None, "NULL\t7"),
      (counter, 41, 0, Some(IC_OP_TYPE_UPDATE), "NULL\t7"),
      (by_conds, 42, 1, None, "5\t7"),
      (by_conds, 42, 1, None, "10\t7"),
    ] {
      let what = format!("row {}, on insert {}", row, on_insert);
      assert_eq!(ic_apid_query_set_program(conn, query, program), 0);
      let text = row.to_string();
      let key = ic_apid_query_key_row(conn, query, &mut len);
      put(key_rec, key, len, &[(id, text.as_str())]);
      let values = ic_apid_query_attr_row(conn, query, &mut len);
      put(key_rec, values, len, &[(id, text.as_str())]);
      write.program_on_insert = on_insert;
      let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "define: {}", message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      let state = finish(conn, trans);
      let said = ic_apid_query_error(conn, query);
      assert_eq!(state, IC_COMMIT_STATE_COMMITTED, "{}: {}", what, said);
      assert_eq!(said, 0, "{}", what);
      let mut given: i64 = -1;
      let has = ic_apid_query_output(conn, query, 0, &mut given);
      assert_eq!(has, output.is_some(), "{}", what);
      if let Some(output) = output {
        assert_eq!(given, output, "{}", what);
      }
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      assert_eq!(capi_wr_row(row), Some(after.to_string()), "{}", what);
    }

    // Only a write can ask for its program on an insert.
    write.kind = IC_WRITE_KIND_UPDATE;
    write.program_on_insert = 1;
    let key = ic_apid_query_key_row(conn, query, &mut len);
    let hint = ic_apid_conn_hint_for_key(conn, table, key_rec, key, len);
    let mut trans: IcTransId = 0;
    assert_eq!(
      ic_apid_conn_start_transaction(conn, hint, table, &mut trans),
      0
    );
    assert_eq!(
      ic_apid_conn_write_key(conn, query, trans, &write),
      IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(ic_apid_conn_rollback_transaction(conn, trans), 0);
    finish(conn, trans);
    assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);

    // Through an executor: row 43 is made by the counter, then found.
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let options = options.assume_init();
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_start(global, &options, &mut executor), 0);
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut etable: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_submitter_table_bind(
      submitter,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut etable,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let mut ekey_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(etable, &id, 1, &mut ekey_rec), 0);
    let mut plain: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(
      ic_op_shape_create(etable, ekey_rec, ekey_rec, &mut plain),
      0
    );
    let mut counting: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(ic_op_shape_with_program(plain, counter, &mut counting), 0);
    let mut request: *mut IcRequest = std::ptr::null_mut();
    assert_eq!(ic_request_create(&mut request), 0);
    let mut op: u32 = 0;
    assert_eq!(
      ic_request_add_write(request, counting, IC_WRITE_KIND_WRITE, &mut op),
      0
    );
    assert_eq!(ic_request_set_program_on_insert(request, op, 1), 0);
    assert_eq!(
      ic_request_set_program_on_insert(request, op + 1, 1),
      IC_ERROR_NO_SUCH_FIELD
    );
    assert_eq!(
      ic_request_set_program_on_insert(std::ptr::null_mut(), op, 1),
      IC_ERROR_NULL_POINTER
    );
    let row = ic_request_key_row(request, op, &mut len);
    put(ekey_rec, row, len, &[(id, "43")]);
    let row = ic_request_attr_row(request, op, &mut len);
    put(ekey_rec, row, len, &[(id, "43")]);
    assert_eq!(ic_request_set_input(request, op, 0, 9), 0);
    for (output, after) in
      [(IC_OP_TYPE_INSERT, "9\t7"), (IC_OP_TYPE_UPDATE, "18\t7")]
    {
      let ret = ic_apid_submitter_execute(submitter, request);
      assert_eq!(ret, 0, "write: {}", message(ret));
      assert_eq!(ic_request_op_error(request, op), 0);
      let mut given: i64 = -1;
      assert!(ic_request_output(request, op, 0, &mut given));
      assert_eq!(given, output);
      assert_eq!(capi_wr_row(43), Some(after.to_string()));
    }

    ic_request_free(request);
    ic_op_shape_free(counting);
    ic_op_shape_free(plain);
    ic_record_free(ekey_rec);
    ic_table_def_free(etable);
    ic_apid_submitter_free(submitter);
    ic_apid_executor_free(executor);
    ic_program_free(by_conds);
    ic_program_free(counter);
    assert_eq!(ic_apid_query_free(conn, query), 0);
    ic_record_free(key_rec);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

// ---- Programs through a unique index ----

/// The table of the test of programs through a unique index, made
/// afresh: code a hundred times the id and val ten times.
fn setup_capi_uidx_table() -> Option<()> {
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi_uidx;
     CREATE TABLE {db}.capi_uidx (
       id INT NOT NULL PRIMARY KEY,
       code INT NOT NULL, val INT, note INT NOT NULL,
       UNIQUE KEY capi_uidx_code (code)
     ) ENGINE=NDB;
     INSERT INTO {db}.capi_uidx VALUES
       (1, 100, 10, 0), (2, 200, 20, 0), (3, 300, 30, 0), (4, 400, 40, 0);",
    db = IC_IT_DB
  ))?;
  Some(())
}

/// Row `id` of `capi_uidx` as MySQL has it: val and note; nothing for
/// no row.
fn capi_uidx_row(id: i64) -> Option<String> {
  mysql(&format!(
    "SELECT val, note FROM {}.capi_uidx WHERE id = {}",
    IC_IT_DB, id
  ))
}

#[test]
fn c_api_updates_and_deletes_through_a_unique_index_run_programs() {
  let global = match connect() {
    Some(global) => global,
    None => return,
  };
  if setup_capi_uidx_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi_uidx");
  let index_name = cs("capi_uidx_code$unique");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local or a row the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let mut index: *mut IcIndexDef = std::ptr::null_mut();
    let ret = ic_apid_conn_index_bind(
      conn,
      db.as_ptr(),
      index_name.as_ptr(),
      table_name.as_ptr(),
      &mut index,
    );
    assert_eq!(ret, 0, "index bind: {}", message(ret));
    let code = field(table, "code");
    let val = field(table, "val");
    let note = field(table, "note");
    let mut key_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &code, 1, &mut key_rec), 0);
    let mut note_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &note, 1, &mut note_rec), 0);

    // Unless val >= input 0 refuse with 6001; output 0 = val as it was;
    // val = val - input 0.
    let mut builder: *mut IcProgramBuilder = std::ptr::null_mut();
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let held = ic_program_column(builder, val);
    let amount = ic_program_input(builder, 0);
    let enough = ic_program_compare(builder, IC_CMP_GE, held, amount);
    assert_eq!(ic_program_refuse_unless(builder, enough, 6001), 0);
    assert_eq!(ic_program_output(builder, 0, held), 0);
    let left = ic_program_subtract(builder, held, amount);
    assert_eq!(ic_program_assign(builder, val, left), 0);
    let mut take: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish_no_condition(builder, &mut take);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    ic_program_builder_free(builder);

    // The condition val = input 0.
    let mut builder: *mut IcProgramBuilder = std::ptr::null_mut();
    assert_eq!(ic_program_builder_create(table, &mut builder), 0);
    let held = ic_program_column(builder, val);
    let read = ic_program_input(builder, 0);
    let same_val = ic_program_compare(builder, IC_CMP_EQ, held, read);
    let mut same: *mut IcProgram = std::ptr::null_mut();
    let ret = ic_program_builder_finish(builder, same_val, &mut same);
    assert_eq!(ret, 0, "finish: {}", message(ret));
    ic_program_builder_free(builder);

    let mut query: IcQueryId = 0;
    assert_eq!(
      ic_apid_query_create_unique(conn, index, key_rec, note_rec, &mut query),
      0
    );
    let mut write = std::mem::MaybeUninit::<IcWriteKeyArgs>::uninit();
    ic_write_key_args_init(
      write.as_mut_ptr(),
      std::mem::size_of::<IcWriteKeyArgs>(),
    );
    let mut write = write.assume_init();
    write.abort_option = IC_IGNORE_ERROR;
    let any = IcTransactionHint {
      kind: IC_HINT_ANY,
      value: 0,
    };
    let mut len: usize = 0;
    // An update of row 1 takes 3, one of row 2 asks for too much; a
    // delete of row 3 misses its condition, and one of row 4 meets it.
    for (program, kind, key, input, said, output, row, after) in [
      (
        take,
        IC_WRITE_KIND_UPDATE,
        "100",
        3,
        0,
        Some(10),
        1,
        Some("7\t5"),
      ),
      (
        take,
        IC_WRITE_KIND_UPDATE,
        "200",
        50,
        6001,
        None,
        2,
        Some("20\t0"),
      ),
      (
        same,
        IC_WRITE_KIND_DELETE,
        "300",
        31,
        IC_NDB_ERROR_NO_SUCH_ROW,
        None,
        3,
        Some("30\t0"),
      ),
      (same, IC_WRITE_KIND_DELETE, "400", 40, 0, None, 4, None),
    ] {
      let what = format!("code {}", key);
      assert_eq!(ic_apid_query_set_program(conn, query, program), 0);
      assert_eq!(ic_apid_query_set_input(conn, query, 0, input), 0);
      let row_key = ic_apid_query_key_row(conn, query, &mut len);
      put(key_rec, row_key, len, &[(code, key)]);
      let values = ic_apid_query_attr_row(conn, query, &mut len);
      put(note_rec, values, len, &[(note, "5")]);
      write.kind = kind;
      let mut trans: IcTransId = 0;
      assert_eq!(
        ic_apid_conn_start_transaction(conn, any, table, &mut trans),
        0
      );
      let ret = ic_apid_conn_write_key(conn, query, trans, &write);
      assert_eq!(ret, 0, "{}: define: {}", what, message(ret));
      assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
      let state = finish(conn, trans);
      assert_eq!(state, IC_COMMIT_STATE_COMMITTED, "{}", what);
      assert_eq!(ic_apid_query_error(conn, query), said, "{}", what);
      let mut given: i64 = -1;
      let has = ic_apid_query_output(conn, query, 0, &mut given);
      assert_eq!(has, output.is_some(), "{}", what);
      if let Some(output) = output {
        assert_eq!(given, output, "{}", what);
      }
      let mut done: IcQueryId = 0;
      while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
      assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
      let seen = capi_uidx_row(row);
      let seen = seen.as_deref().filter(|text| !text.is_empty());
      assert_eq!(seen, after, "{}", what);
    }

    // A write through an index is refused with a program as without.
    write.kind = IC_WRITE_KIND_WRITE;
    let mut trans: IcTransId = 0;
    assert_eq!(
      ic_apid_conn_start_transaction(conn, any, table, &mut trans),
      0
    );
    assert_eq!(
      ic_apid_conn_write_key(conn, query, trans, &write),
      IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(ic_apid_conn_rollback_transaction(conn, trans), 0);
    finish(conn, trans);
    assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);

    // Through an executor: a shape through the index takes a program.
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let options = options.assume_init();
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_start(global, &options, &mut executor), 0);
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut etable: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_submitter_table_bind(
      submitter,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut etable,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let mut eindex: *mut IcIndexDef = std::ptr::null_mut();
    let ret = ic_apid_submitter_index_bind(
      submitter,
      db.as_ptr(),
      index_name.as_ptr(),
      table_name.as_ptr(),
      &mut eindex,
    );
    assert_eq!(ret, 0, "index bind: {}", message(ret));
    let mut ekey_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(etable, &code, 1, &mut ekey_rec), 0);
    let mut enote_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(etable, &note, 1, &mut enote_rec),
      0
    );
    let mut plain: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(
      ic_op_shape_create_unique(eindex, ekey_rec, enote_rec, &mut plain),
      0
    );
    let mut taking: *mut IcOpShape = std::ptr::null_mut();
    assert_eq!(ic_op_shape_with_program(plain, take, &mut taking), 0);
    let mut request: *mut IcRequest = std::ptr::null_mut();
    assert_eq!(ic_request_create(&mut request), 0);
    let mut op: u32 = 0;
    assert_eq!(
      ic_request_add_write(request, taking, IC_WRITE_KIND_UPDATE, &mut op),
      0
    );
    let row = ic_request_key_row(request, op, &mut len);
    put(ekey_rec, row, len, &[(code, "100")]);
    let row = ic_request_attr_row(request, op, &mut len);
    put(enote_rec, row, len, &[(note, "6")]);
    assert_eq!(ic_request_set_input(request, op, 0, 2), 0);
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, 0, "update: {}", message(ret));
    assert_eq!(ic_request_op_error(request, op), 0);
    let mut given: i64 = -1;
    assert!(ic_request_output(request, op, 0, &mut given));
    assert_eq!(given, 7);
    assert_eq!(capi_uidx_row(1), Some("5\t6".to_string()));

    ic_request_free(request);
    ic_op_shape_free(taking);
    ic_op_shape_free(plain);
    ic_record_free(enote_rec);
    ic_record_free(ekey_rec);
    ic_index_def_free(eindex);
    ic_table_def_free(etable);
    ic_apid_submitter_free(submitter);
    ic_apid_executor_free(executor);
    ic_program_free(same);
    ic_program_free(take);
    assert_eq!(ic_apid_query_free(conn, query), 0);
    ic_record_free(note_rec);
    ic_record_free(key_rec);
    ic_index_def_free(index);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

// ---- AUTO_INCREMENT ----

/// The tables of the AUTO_INCREMENT test, made afresh: one with such a
/// column, two rows of MySQL's in it, one without, and one without a
/// primary key.
fn setup_capi_ai_tables() -> Option<()> {
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi_ai;
     DROP TABLE IF EXISTS {db}.capi_ai_plain;
     DROP TABLE IF EXISTS {db}.capi_ai_nopk;
     CREATE TABLE {db}.capi_ai_nopk (a INT) ENGINE=NDB;
     CREATE TABLE {db}.capi_ai (
       id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
       val INT
     ) ENGINE=NDB;
     CREATE TABLE {db}.capi_ai_plain (id INT NOT NULL PRIMARY KEY)
       ENGINE=NDB;
     INSERT INTO {db}.capi_ai (val) VALUES (1), (2);",
    db = IC_IT_DB
  ))?;
  Some(())
}

/// Whether a field is the table's AUTO_INCREMENT column, and whether it
/// is its hidden key, as `IC_FIELD_INFO` says.
///
/// # Safety
///
/// `table` is a table handle not yet freed.
unsafe fn field_flags(table: *const IcTableDef, id: u32) -> (bool, bool) {
  let mut info = std::mem::MaybeUninit::<IcFieldInfo>::uninit();
  // SAFETY: the caller's promise; the struct is a local of the size
  // given, written whole on success.
  unsafe {
    let ret = ic_table_def_field(
      table,
      id,
      info.as_mut_ptr(),
      std::mem::size_of::<IcFieldInfo>(),
    );
    assert_eq!(ret, 0, "field {}: {}", id, message(ret));
    let info = info.assume_init();
    (info.auto_increment, info.hidden_key)
  }
}

/// The counter as a peek on a connection gives it.
///
/// # Safety
///
/// `conn` and `table` are handles not yet freed.
unsafe fn peek(conn: *mut IcApidConnection, table: *const IcTableDef) -> u64 {
  let mut next: u64 = 0;
  // SAFETY: the caller's promise; `next` is a local.
  let ret = unsafe { ic_apid_conn_auto_increment_peek(conn, table, &mut next) };
  assert_eq!(ret, 0, "peek: {}", message(ret));
  next
}

#[test]
fn c_api_auto_increment_on_a_connection_and_through_an_executor() {
  // 100 values a refill, where the default is 4096.
  let global = match connect_with(|o| o.auto_increment_prefetch = 100) {
    Some(global) => global,
    None => return,
  };
  if setup_capi_ai_tables().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let ai_name = cs("capi_ai");
  let plain_name = cs("capi_ai_plain");
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret =
      ic_apid_conn_table_bind(conn, db.as_ptr(), ai_name.as_ptr(), &mut table);
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let mut plain: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      plain_name.as_ptr(),
      &mut plain,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    assert_eq!(field_flags(table, field(table, "id")), (true, false));
    assert_eq!(field_flags(table, field(table, "val")), (false, false));
    assert_eq!(field_flags(plain, field(plain, "id")), (false, false));
    let mut value: u64 = 0;
    assert_eq!(
      ic_apid_conn_auto_increment(conn, plain, &mut value),
      IC_ERROR_NO_AUTO_INCREMENT
    );

    // A table without a primary key: its hidden key, last, flagged as
    // such, takes its values from the counter in turn.
    let nopk_name = cs("capi_ai_nopk");
    let mut nopk: *mut IcTableDef = std::ptr::null_mut();
    let ret =
      ic_apid_conn_table_bind(conn, db.as_ptr(), nopk_name.as_ptr(), &mut nopk);
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let hidden = field(nopk, "$PK");
    assert_eq!(hidden + 1, ic_table_def_num_fields(nopk));
    assert_eq!(field_flags(nopk, hidden), (true, true));
    assert_eq!(field_flags(nopk, field(nopk, "a")), (false, false));
    let mut key: u64 = 0;
    assert_eq!(ic_apid_conn_auto_increment(conn, nopk, &mut key), 0);
    assert_eq!(ic_apid_conn_auto_increment(conn, nopk, &mut value), 0);
    assert_eq!(value, key + 1);
    ic_table_def_free(nopk);

    // The global's prefetch: 100 reserved at once, then handed out in
    // turn.
    let before = peek(conn, table);
    assert!(before > 2, "the counter at {} after MySQL's", before);
    let mut first: u64 = 0;
    let ret = ic_apid_conn_auto_increment(conn, table, &mut first);
    assert_eq!(ret, 0, "a value: {}", message(ret));
    assert!(first >= before, "{} below the counter {}", first, before);
    let after = peek(conn, table);
    assert!(after >= first + 100, "the counter at {}", after);
    assert!(after < first + 4096, "the default reserved: {}", after);
    let mut second: u64 = 0;
    assert_eq!(ic_apid_conn_auto_increment(conn, table, &mut second), 0);
    assert_eq!(second, first + 1);

    // A block the range left cannot hold has a refill of its own, of
    // just the block, as it is larger than the prefetch.
    let mut block: u64 = 0;
    let ret = ic_apid_conn_auto_increment_block(conn, table, 150, &mut block);
    assert_eq!(ret, 0, "a block: {}", message(ret));
    assert!(block >= after, "{} below {}", block, after);
    assert!(peek(conn, table) >= block + 150, "the block reserved");

    // The table's own prefetch, set through one handle, holds for the
    // handle an executor bound, and the two share the range.
    assert_eq!(ic_table_def_set_auto_increment_prefetch(table, 1000), 0);
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    let ret = ic_apid_executor_start(global, std::ptr::null(), &mut executor);
    assert_eq!(ret, 0, "start: {}", message(ret));
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut through: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_submitter_table_bind(
      submitter,
      db.as_ptr(),
      ai_name.as_ptr(),
      &mut through,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let mut third: u64 = 0;
    let ret = ic_apid_submitter_auto_increment(submitter, through, &mut third);
    assert_eq!(ret, 0, "a value: {}", message(ret));
    assert!(third >= block + 150, "{} within the block", third);
    let mut counter: u64 = 0;
    let ret =
      ic_apid_submitter_auto_increment_peek(submitter, through, &mut counter);
    assert_eq!(ret, 0, "peek: {}", message(ret));
    assert!(counter >= third + 1000, "the counter at {}", counter);
    let mut fourth: u64 = 0;
    assert_eq!(ic_apid_conn_auto_increment(conn, table, &mut fourth), 0);
    assert_eq!(fourth, third + 1);
    let mut five: u64 = 0;
    let ret =
      ic_apid_submitter_auto_increment_block(submitter, through, 5, &mut five);
    assert_eq!(ret, 0, "a block: {}", message(ret));
    assert_eq!(five, fourth + 1);

    // An explicit value past the counter, said through the submitter,
    // moves it for the connection; one below what was handed out moves
    // nothing.
    let high = counter + 10_000;
    let ret = ic_apid_submitter_auto_increment_seen(submitter, through, high);
    assert_eq!(ret, 0, "seen: {}", message(ret));
    let moved = peek(conn, table);
    assert!(moved > high, "the counter at {} after {}", moved, high);
    assert_eq!(ic_apid_conn_auto_increment_seen(conn, table, first), 0);
    assert_eq!(peek(conn, table), moved);
    let mut beyond: u64 = 0;
    assert_eq!(ic_apid_conn_auto_increment(conn, table, &mut beyond), 0);
    assert!(beyond > high, "{} not past {}", beyond, high);

    // MySQL takes ours, and its own next values are none of them.
    mysql(&format!(
      "INSERT INTO {db}.capi_ai VALUES
         ({a}, 10), ({b}, 10), ({c}, 10), ({d}, 10), ({e}, 10), ({f}, 10);
       INSERT INTO {db}.capi_ai (val) VALUES (20), (20);",
      db = IC_IT_DB,
      a = first,
      b = second,
      c = block,
      d = third,
      e = fourth,
      f = beyond
    ))
    .expect("a MySQL client");
    let total = mysql(&format!("SELECT COUNT(*) FROM {}.capi_ai", IC_IT_DB));
    assert_eq!(total.as_deref(), Some("10"));

    // A stopped executor's submitter refuses, as it refuses everything.
    ic_apid_executor_free(executor);
    assert_eq!(
      ic_apid_submitter_auto_increment(submitter, through, &mut value),
      IC_ERROR_EXECUTOR_STOPPED
    );
    ic_apid_submitter_free(submitter);
    ic_table_def_free(through);
    ic_table_def_free(plain);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

/// The table of the blob group: a TEXT and a LONGBLOB, and a unique
/// code.
fn setup_capi_blob_table() -> Option<()> {
  mysql(&format!(
    "CREATE DATABASE IF NOT EXISTS {db};
     DROP TABLE IF EXISTS {db}.capi_blob;
     CREATE TABLE {db}.capi_blob (
       id INT NOT NULL PRIMARY KEY,
       code INT NOT NULL,
       doc TEXT,
       data LONGBLOB,
       UNIQUE KEY capi_blob_code (code)
     ) ENGINE=NDB;",
    db = IC_IT_DB
  ))?;
  Some(())
}

/// A value of `len` bytes that differs from `seed` to `seed`, letters
/// for a TEXT.
fn pattern(len: usize, seed: u32, text: bool) -> Vec<u8> {
  let mut value = Vec::with_capacity(len);
  let mut i: u32 = 0;
  while value.len() < len {
    let n = i.wrapping_mul(2_654_435_761).wrapping_add(seed) >> 13;
    if text {
      value.push(b'a' + (n % 26) as u8);
    } else {
      value.push(n as u8);
    }
    i += 1;
  }
  value
}

/// The CRC-32 MySQL's CRC32() gives.
fn crc32(bytes: &[u8]) -> u32 {
  let mut table = [0u32; 256];
  for (i, entry) in table.iter_mut().enumerate() {
    let mut c = i as u32;
    for _ in 0..8 {
      if c & 1 != 0 {
        c = 0xEDB8_8320 ^ (c >> 1);
      } else {
        c >>= 1;
      }
    }
    *entry = c;
  }
  let mut crc: u32 = 0xFFFF_FFFF;
  for byte in bytes {
    crc = table[((crc ^ *byte as u32) & 0xFF) as usize] ^ (crc >> 8);
  }
  crc ^ 0xFFFF_FFFF
}

/// What MySQL reads of a value: its length and CRC-32, tab separated,
/// `NULL\tNULL` for NULL.
fn read_back(value: Option<&[u8]>) -> String {
  match value {
    Some(bytes) => format!("{}\t{}", bytes.len(), crc32(bytes)),
    None => "NULL\tNULL".to_string(),
  }
}

/// What MySQL reads of row `id`'s doc and data.
fn mysql_blobs(id: u32) -> String {
  mysql(&format!(
    "SELECT LENGTH(doc), CRC32(doc), LENGTH(data), CRC32(data)
       FROM {}.capi_blob WHERE id = {}",
    IC_IT_DB, id
  ))
  .expect("a MySQL client")
}

/// A blob value as C was given it, copied: `None` for NULL.
///
/// # Safety
///
/// A non-null `value` points to `len` readable bytes.
unsafe fn c_value(value: *const u8, len: usize) -> Option<Vec<u8>> {
  if value.is_null() {
    return None;
  }
  // SAFETY: the caller's promise.
  Some(unsafe { std::slice::from_raw_parts(value, len) }.to_vec())
}

/// A query's blob value, copied.
///
/// # Safety
///
/// `conn` is a connection handle not yet freed.
unsafe fn query_value(
  conn: *mut IcApidConnection,
  query: IcQueryId,
  field_id: u32,
) -> Option<Vec<u8>> {
  let mut value: *const u8 = std::ptr::null();
  let mut len: usize = 0;
  // SAFETY: the caller's promise; the rest are locals.
  unsafe {
    let ret = ic_apid_query_blob(conn, query, field_id, &mut value, &mut len);
    assert_eq!(ret, 0, "field {}: {}", field_id, message(ret));
    c_value(value, len)
  }
}

/// A request operation's blob value, copied.
///
/// # Safety
///
/// `request` is a request handle not yet freed, not being run.
unsafe fn op_value(
  request: *const IcRequest,
  op: u32,
  field_id: u32,
) -> Option<Vec<u8>> {
  let mut value: *const u8 = std::ptr::null();
  let mut len: usize = 0;
  // SAFETY: the caller's promise; the rest are locals.
  unsafe {
    let ret = ic_request_blob(request, op, field_id, &mut value, &mut len);
    assert_eq!(ret, 0, "op {} field {}: {}", op, field_id, message(ret));
    c_value(value, len)
  }
}

/// What [`run_alone`] defines: a read or a write, of an `IC_READ_KIND_*`
/// or `IC_WRITE_KIND_*` kind.
enum Define {
  Read(u32),
  Write(u32),
}

/// Run a query as a transaction of its own over `table`, defined as
/// `define` says, and give how the transaction ended.
///
/// # Safety
///
/// `conn` and `table` are handles not yet freed.
unsafe fn run_alone(
  conn: *mut IcApidConnection,
  table: *const IcTableDef,
  query: IcQueryId,
  define: Define,
) -> u32 {
  let any = IcTransactionHint {
    kind: IC_HINT_ANY,
    value: 0,
  };
  let mut trans: IcTransId = 0;
  // SAFETY: the caller's promise; the rest are locals.
  unsafe {
    assert_eq!(
      ic_apid_conn_start_transaction(conn, any, table, &mut trans),
      0
    );
    let ret = match define {
      Define::Read(kind) => {
        let mut read = std::mem::MaybeUninit::<IcReadKeyArgs>::uninit();
        ic_read_key_args_init(
          read.as_mut_ptr(),
          std::mem::size_of::<IcReadKeyArgs>(),
        );
        let mut read = read.assume_init();
        read.kind = kind;
        ic_apid_conn_read_key(conn, query, trans, &read)
      }
      Define::Write(kind) => {
        let mut write = std::mem::MaybeUninit::<IcWriteKeyArgs>::uninit();
        ic_write_key_args_init(
          write.as_mut_ptr(),
          std::mem::size_of::<IcWriteKeyArgs>(),
        );
        let mut write = write.assume_init();
        write.kind = kind;
        ic_apid_conn_write_key(conn, query, trans, &write)
      }
    };
    assert_eq!(ret, 0, "define: {}", message(ret));
    assert_eq!(ic_apid_conn_commit_transaction(conn, trans), 0);
    let state = finish(conn, trans);
    let mut done: IcQueryId = 0;
    while ic_apid_conn_get_next_executed_query(conn, &mut done) {}
    assert_eq!(ic_apid_conn_close_transaction(conn, trans), 0);
    state
  }
}

#[test]
fn c_api_blob_values_on_a_connection_through_an_executor_and_the_helpers() {
  // A small round, so that the values below go in several.
  let global = match connect_with(|options| options.blob_round_bytes = 16_384) {
    Some(global) => global,
    None => return,
  };
  if setup_capi_blob_table().is_none() {
    // SAFETY: the handle connect made.
    unsafe { ic_apid_global_free(global) };
    return;
  }
  let db = cs(IC_IT_DB);
  let table_name = cs("capi_blob");
  let index_name = cs("capi_blob_code$unique");
  let doc_value = pattern(5_000, 1, true);
  let data_value = pattern(40_000, 2, false);
  // SAFETY: every handle below is used while alive and freed once;
  // every pointer is to a local, or to a row or value the library gave.
  unsafe {
    let mut conn: *mut IcApidConnection = std::ptr::null_mut();
    assert_eq!(ic_apid_global_create_connection(global, &mut conn), 0);
    let mut table: *mut IcTableDef = std::ptr::null_mut();
    let ret = ic_apid_conn_table_bind(
      conn,
      db.as_ptr(),
      table_name.as_ptr(),
      &mut table,
    );
    assert_eq!(ret, 0, "bind: {}", message(ret));
    let id = field(table, "id");
    let code = field(table, "code");
    let doc = field(table, "doc");
    let data = field(table, "data");
    let mut key_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &id, 1, &mut key_rec), 0);
    let fields = [id, code, doc, data];
    let mut rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, fields.as_ptr(), 4, &mut rec),
      0
    );

    // An insert on a connection: one value set, one filled in place.
    let mut query: IcQueryId = 0;
    let ret = ic_apid_query_create(conn, table, key_rec, rec, &mut query);
    assert_eq!(ret, 0, "a query naming blob fields: {}", message(ret));
    let mut len: usize = 0;
    let key = ic_apid_query_key_row(conn, query, &mut len);
    put(key_rec, key, len, &[(id, "1")]);
    let attr = ic_apid_query_attr_row(conn, query, &mut len);
    put(rec, attr, len, &[(id, "1"), (code, "101")]);
    let ret = ic_apid_query_set_blob(
      conn,
      query,
      doc,
      doc_value.as_ptr(),
      doc_value.len(),
    );
    assert_eq!(ret, 0, "set: {}", message(ret));
    // A length no column holds is refused before any room is made for
    // it, and the pointer left alone.
    let mut buffer: *mut u8 = std::ptr::null_mut();
    let ret =
      ic_apid_query_blob_buffer(conn, query, data, usize::MAX, &mut buffer);
    assert_eq!(ret, IC_NDB_ERROR_BLOB_TOO_LONG);
    assert!(buffer.is_null());
    let ret = ic_apid_query_blob_buffer(
      conn,
      query,
      data,
      data_value.len(),
      &mut buffer,
    );
    assert_eq!(ret, 0, "buffer: {}", message(ret));
    std::ptr::copy_nonoverlapping(
      data_value.as_ptr(),
      buffer,
      data_value.len(),
    );
    let ret = ic_apid_query_set_blob(conn, query, code, std::ptr::null(), 0);
    assert_eq!(ret, IC_ERROR_NO_SUCH_FIELD, "code is no blob field");
    let state =
      run_alone(conn, table, query, Define::Write(IC_WRITE_KIND_INSERT));
    assert_eq!(state, IC_COMMIT_STATE_COMMITTED);
    assert_eq!(ic_apid_query_error(conn, query), 0);
    let want = format!(
      "{}\t{}",
      read_back(Some(&doc_value)),
      read_back(Some(&data_value))
    );
    assert_eq!(mysql_blobs(1), want);

    // Read back on the same query, committed, then locking first: the
    // values come back whole, an empty one not NULL.
    for lock_first in [false, true] {
      assert_eq!(ic_apid_query_set_blob_null(conn, query, doc), 0);
      assert_eq!(
        ic_apid_query_set_blob(conn, query, data, b"x".as_ptr(), 1),
        0
      );
      assert_eq!(
        ic_apid_query_set_blob_lock_first(conn, query, lock_first),
        0
      );
      let state =
        run_alone(conn, table, query, Define::Read(IC_READ_KIND_COMMITTED));
      assert_eq!(state, IC_COMMIT_STATE_COMMITTED);
      assert_eq!(ic_apid_query_error(conn, query), 0);
      assert!(query_value(conn, query, doc) == Some(doc_value.clone()));
      assert!(query_value(conn, query, data) == Some(data_value.clone()));
    }
    assert_eq!(ic_apid_query_set_blob_lock_first(conn, query, false), 0);
    assert_eq!(ic_apid_query_set_blob_probe(conn, query, false), 0);

    // Through the unique index, a read and an update.
    let mut index: *mut IcIndexDef = std::ptr::null_mut();
    let ret = ic_apid_conn_index_bind(
      conn,
      db.as_ptr(),
      index_name.as_ptr(),
      table_name.as_ptr(),
      &mut index,
    );
    assert_eq!(ret, 0, "index bind: {}", message(ret));
    let mut code_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(ic_record_create_default(table, &code, 1, &mut code_rec), 0);
    let value_fields = [doc, data];
    let mut value_rec: *mut IcRecord = std::ptr::null_mut();
    assert_eq!(
      ic_record_create_default(table, value_fields.as_ptr(), 2, &mut value_rec),
      0
    );
    let mut unique: IcQueryId = 0;
    let ret = ic_apid_query_create_unique(
      conn,
      index,
      code_rec,
      value_rec,
      &mut unique,
    );
    assert_eq!(
      ret,
      0,
      "a unique query naming blob fields: {}",
      message(ret)
    );
    let key = ic_apid_query_key_row(conn, unique, &mut len);
    put(code_rec, key, len, &[(code, "101")]);
    let state =
      run_alone(conn, table, unique, Define::Read(IC_READ_KIND_LOCKED));
    assert_eq!(state, IC_COMMIT_STATE_COMMITTED);
    assert!(query_value(conn, unique, doc) == Some(doc_value.clone()));
    assert!(query_value(conn, unique, data) == Some(data_value.clone()));
    let empty = ic_apid_query_set_blob(conn, unique, doc, std::ptr::null(), 0);
    assert_eq!(empty, 0);
    assert_eq!(ic_apid_query_set_blob_null(conn, unique, data), 0);
    let state =
      run_alone(conn, table, unique, Define::Write(IC_WRITE_KIND_UPDATE));
    assert_eq!(state, IC_COMMIT_STATE_COMMITTED);
    assert_eq!(mysql_blobs(1), "0\t0\tNULL\tNULL");
    let empty = query_value(conn, unique, doc);
    assert!(empty == Some(Vec::new()), "empty, not NULL");

    // Through an executor: one request writes row 1 again and inserts
    // row 2, another reads both.
    let mut options = std::mem::MaybeUninit::<IcExecutorOptions>::uninit();
    ic_executor_options_init(
      options.as_mut_ptr(),
      std::mem::size_of::<IcExecutorOptions>(),
    );
    let options = options.assume_init();
    let mut executor: *mut IcApidExecutor = std::ptr::null_mut();
    let ret = ic_apid_executor_start(global, &options, &mut executor);
    assert_eq!(ret, 0, "start: {}", message(ret));
    let mut submitter: *mut IcApidSubmitter = std::ptr::null_mut();
    assert_eq!(ic_apid_executor_submitter(executor, &mut submitter), 0);
    let mut shape: *mut IcOpShape = std::ptr::null_mut();
    let ret = ic_op_shape_create(table, key_rec, rec, &mut shape);
    assert_eq!(ret, 0, "a shape naming blob fields: {}", message(ret));
    let mut request: *mut IcRequest = std::ptr::null_mut();
    assert_eq!(ic_request_create(&mut request), 0);
    for (key, unique_code, kind) in [
      ("1", "101", IC_WRITE_KIND_WRITE),
      ("2", "102", IC_WRITE_KIND_INSERT),
    ] {
      let mut op: u32 = 0;
      assert_eq!(ic_request_add_write(request, shape, kind, &mut op), 0);
      let row = ic_request_key_row(request, op, &mut len);
      put(key_rec, row, len, &[(id, key)]);
      let row = ic_request_attr_row(request, op, &mut len);
      put(rec, row, len, &[(id, key), (code, unique_code)]);
      let ret = ic_request_set_blob(
        request,
        op,
        doc,
        doc_value.as_ptr(),
        doc_value.len(),
      );
      assert_eq!(ret, 0, "set: {}", message(ret));
      let mut buffer: *mut u8 = std::ptr::null_mut();
      let ret =
        ic_request_blob_buffer(request, op, data, usize::MAX, &mut buffer);
      assert_eq!(ret, IC_NDB_ERROR_BLOB_TOO_LONG);
      assert!(buffer.is_null());
      let ret = ic_request_blob_buffer(
        request,
        op,
        data,
        data_value.len(),
        &mut buffer,
      );
      assert_eq!(ret, 0, "buffer: {}", message(ret));
      std::ptr::copy_nonoverlapping(
        data_value.as_ptr(),
        buffer,
        data_value.len(),
      );
      assert_eq!(ic_request_set_blob_probe(request, op, true), 0);
    }
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, 0, "the writes: {}", message(ret));
    assert_eq!(mysql_blobs(1), want);
    assert_eq!(mysql_blobs(2), want);
    assert_eq!(ic_request_clear(request), 0);
    for key in ["1", "2"] {
      let mut op: u32 = 0;
      assert_eq!(
        ic_request_add_read(request, shape, IC_READ_KIND_COMMITTED, &mut op),
        0
      );
      assert_eq!(ic_request_set_blob_lock_first(request, op, true), 0);
      let row = ic_request_key_row(request, op, &mut len);
      put(key_rec, row, len, &[(id, key)]);
    }
    let ret = ic_apid_submitter_execute(submitter, request);
    assert_eq!(ret, 0, "the reads: {}", message(ret));
    for op in [0, 1] {
      assert_eq!(ic_request_op_error(request, op), 0);
      assert!(op_value(request, op, doc) == Some(doc_value.clone()));
      assert!(op_value(request, op, data) == Some(data_value.clone()));
    }
    let mut stats = std::mem::MaybeUninit::<IcExecutorStats>::uninit();
    let ret = ic_apid_executor_stats(
      executor,
      stats.as_mut_ptr(),
      std::mem::size_of::<IcExecutorStats>(),
    );
    assert_eq!(ret, 0);
    let stats = stats.assume_init();
    assert!(stats.blob_rounds > 0, "values of several rounds");

    // The synchronous calls, with a holder: row 3 written, read back,
    // and every row deleted with its parts.
    let mut values: *mut IcBlobValues = std::ptr::null_mut();
    assert_eq!(ic_blob_values_create(rec, &mut values), 0);
    let ret =
      ic_blob_values_set(values, doc, doc_value.as_ptr(), doc_value.len());
    assert_eq!(ret, 0, "set: {}", message(ret));
    assert_eq!(ic_blob_values_set_null(values, data), 0);
    // A buffer of a length no column holds is refused, the field NULL
    // as it was.
    let mut at: *mut u8 = std::ptr::null_mut();
    let ret = ic_blob_values_buffer(values, data, usize::MAX, &mut at);
    assert_eq!(ret, IC_NDB_ERROR_BLOB_TOO_LONG);
    assert!(at.is_null());
    let mut row = vec![0u8; ic_record_row_size(rec) as usize];
    put(
      rec,
      row.as_mut_ptr(),
      row.len(),
      &[(id, "3"), (code, "103")],
    );
    let mut key = vec![0u8; ic_record_row_size(key_rec) as usize];
    put(key_rec, key.as_mut_ptr(), key.len(), &[(id, "3")]);
    let ret = ic_apid_conn_write_blobs(
      conn,
      IC_WRITE_KIND_INSERT,
      key_rec,
      key.as_ptr(),
      key.len(),
      rec,
      row.as_ptr(),
      row.len(),
      values,
    );
    assert_eq!(ret, 0, "write: {}", message(ret));
    assert_eq!(
      mysql_blobs(3),
      format!("{}\tNULL\tNULL", read_back(Some(&doc_value)))
    );
    ic_blob_values_clear(values);
    let mut found = false;
    let mut out = vec![0u8; row.len()];
    let ret = ic_apid_conn_read_committed_blobs(
      conn,
      key_rec,
      key.as_ptr(),
      key.len(),
      rec,
      out.as_mut_ptr(),
      out.len(),
      values,
      &mut found,
    );
    assert_eq!(ret, 0, "read: {}", message(ret));
    assert!(found);
    assert_eq!(get(rec, out.as_ptr(), out.len(), code), "103");
    let mut value: *const u8 = std::ptr::null();
    assert_eq!(ic_blob_values_get(values, doc, &mut value, &mut len), 0);
    assert!(c_value(value, len) == Some(doc_value.clone()));
    assert_eq!(ic_blob_values_get(values, data, &mut value, &mut len), 0);
    assert!(value.is_null(), "NULL");
    let ret = ic_blob_values_get(values, code, &mut value, &mut len);
    assert_eq!(ret, IC_ERROR_NO_SUCH_FIELD);
    for key_text in ["1", "2", "3"] {
      put(key_rec, key.as_mut_ptr(), key.len(), &[(id, key_text)]);
      let ret = ic_apid_conn_write(
        conn,
        IC_WRITE_KIND_DELETE,
        key_rec,
        key.as_ptr(),
        key.len(),
        key_rec,
        key.as_ptr(),
        key.len(),
      );
      assert_eq!(ret, 0, "delete {}: {}", key_text, message(ret));
    }
    assert_eq!(
      mysql(&format!("SELECT COUNT(*) FROM {}.capi_blob", IC_IT_DB)),
      Some("0".to_string())
    );

    ic_blob_values_free(values);
    ic_request_free(request);
    ic_op_shape_free(shape);
    ic_apid_submitter_free(submitter);
    ic_apid_executor_free(executor);
    assert_eq!(ic_apid_query_free(conn, unique), 0);
    assert_eq!(ic_apid_query_free(conn, query), 0);
    ic_record_free(value_rec);
    ic_record_free(code_rec);
    ic_record_free(rec);
    ic_record_free(key_rec);
    ic_index_def_free(index);
    ic_table_def_free(table);
    ic_apid_conn_free(conn);
    ic_apid_global_free(global);
  }
}

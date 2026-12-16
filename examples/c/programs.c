/* programs: a tour of what a program run in the data nodes can do
 * (doc/user-guide.md, section 6), one exercise for each, to read, run
 * and change.
 *
 * 1. Checks: ic_program_refuse_unless and ic_program_refuse_if, with
 *    codes of the application's own, and how the two differ for a NULL.
 * 2. Values and outputs: arithmetic and bitwise values worked out on
 *    the row and given back by a read, without the columns travelling.
 * 3. Patterns: ic_program_like and ic_program_not_like as a scan's
 *    filter.
 * 4. A scan with outputs, and ic_program_stop_after, which ends each
 *    fragment at its first row.
 * 5. A program on a write: a counter that starts on the row the write
 *    inserts, with ic_program_inserts and program_on_insert.
 * 6. Instructions: a loop, a column compared where it lies, and a
 *    column read into the program's memory.
 * 7. Through a unique index: an update and a delete of the row found
 *    by its unique key, each with a program.
 *
 * Each exercise is a function of its own, and main calls them in order.
 * It works on ic_ex.t1 (examples/setup.sql), on rows 400 to 409 and
 * 420, which no other example writes.
 *
 *   ./programs [connectstring]
 *
 * Copyright (c) 2026 Hopsworks and/or its affiliates.
 * Licensed under the MIT License. See LICENSE in the repository root. */
#include "t1.h"

/* This example's rows: ids from EX_FIRST up, code the same as id.
 *
 *   id   val   name
 *   400  0     'apple 0'
 *   401  10    'pear 1'
 *   402  20    'apple 2'
 *   ...
 *   407  70    'pear 7'
 *   408  80    NULL
 *   409  NULL  'pear 9'
 */
#define EX_FIRST 400
#define EX_ROWS 10
/* The row whose name is NULL, and the row whose val is NULL. */
#define EX_NO_NAME (EX_FIRST + 8)
#define EX_NO_VAL (EX_FIRST + 9)
/* The row exercise 5 deletes and writes. */
#define EX_COUNTER 420

/* Codes of this example's own, which an application's are from
 * IC_NDB_ERROR_OWN_FIRST to IC_NDB_ERROR_OWN_LAST, 6000 to 6999. */
#define EX_NOT_OURS 6001   /* the row's code is not the caller's */
#define EX_TOO_LITTLE 6002 /* val is less than the amount to take */
#define EX_BELOW_FIVE 6003 /* refuse_if(val < 5) met */
#define EX_NOT_FIVE 6004   /* refuse_unless(val >= 5) missed */
#define EX_THAT_NAME 6010  /* the instructions found the name they refuse */
#define EX_NAMELESS 6011   /* the instructions found no name */

/* What a query is run as, by run_query. */
enum op {
  OP_READ,           /* a read by primary key into the attribute row */
  OP_UPDATE,         /* an update of the row, which must be there */
  OP_DELETE,         /* a delete of the row, which must be there */
  OP_WRITE,          /* an update of the row if it is there, else an insert */
  OP_WRITE_ON_INSERT /* a write whose program runs on an inserted row too */
};

/* What the exercises share: the table, its field ids, and records over
 * struct t1_row. */
struct ex {
  IC_APID_CONNECTION *conn;
  IC_TABLE_DEF *table;
  uint32_t id, val, code, name;
  IC_RECORD *rec;      /* every field */
  IC_RECORD *id_rec;   /* id alone: the key */
  IC_RECORD *name_rec; /* name alone */
  IC_RECORD *val_rec;  /* val alone */
  IC_RECORD *key_code; /* id and code: what an insert cannot do without */
};

/* A record over the NOT NULL fields named, id or code or both, in a
 * struct t1_row. */
static IC_RECORD *plain_record(const IC_TABLE_DEF *table, int with_code)
{
  IC_FIELD_SPEC spec[2];
  IC_RECORD *rec;
  uint32_t n = 0;

  spec[n].field_id = ex_field(table, "id");
  spec[n].offset = offsetof(struct t1_row, id);
  spec[n].null_byte_offset = IC_NO_NULL_BIT;
  spec[n].null_bit = 0;
  n++;
  if (with_code) {
    spec[n].field_id = ex_field(table, "code");
    spec[n].offset = offsetof(struct t1_row, code);
    spec[n].null_byte_offset = IC_NO_NULL_BIT;
    spec[n].null_bit = 0;
    n++;
  }
  EX_CHECK(ic_record_create(table, spec, n, sizeof(struct t1_row), &rec));
  return rec;
}

/* Write this example's rows, over whatever an earlier run left. */
static void write_rows(const struct ex *x)
{
  struct t1_row row;
  char name[16];
  uint32_t place, id;

  for (place = 0; place < EX_ROWS; place++) {
    id = EX_FIRST + place;
    snprintf(name, sizeof name, "%s %u", place % 2 ? "pear" : "apple",
             (unsigned)place);
    ex_fill(&row, id, (int32_t)(place * 10), id,
            id == EX_NO_NAME ? NULL : name);
    if (id == EX_NO_VAL)
      row.null_bits |= EX_VAL_NULL;
    EX_CHECK(ic_apid_conn_write(x->conn, IC_WRITE_KIND_WRITE, x->rec,
                                (const uint8_t *)&row, sizeof row, x->rec,
                                (const uint8_t *)&row, sizeof row));
  }
}

/* Put a row into a query's key row and attribute row. Every record
 * here is over struct t1_row, so one row serves both. */
static void put_rows(const struct ex *x, IC_QUERY_ID query,
                     const struct t1_row *row)
{
  size_t len;

  memcpy(ic_apid_query_key_row(x->conn, query, &len), row, sizeof *row);
  memcpy(ic_apid_query_attr_row(x->conn, query, &len), row, sizeof *row);
}

/* Run query as op says, as a transaction of its own, and wait: 0 if it
 * committed, else the code of the error it ended with, the query's or
 * the transaction's. The query is taken back from the executed list,
 * and keeps its results until its next use. */
static int32_t run_query(const struct ex *x, IC_QUERY_ID query, enum op op)
{
  IC_TRANSACTION_HINT hint;
  IC_READ_KEY_ARGS read_args;
  IC_WRITE_KEY_ARGS write_args;
  IC_TRANS_ID trans;
  IC_QUERY_ID done;
  uint32_t state;
  int32_t error;

  hint.kind = IC_HINT_ANY;
  hint.value = 0;
  EX_CHECK(ic_apid_conn_start_transaction(x->conn, hint, x->table, &trans));
  if (op == OP_READ) {
    ic_read_key_args_init(&read_args, sizeof read_args);
    EX_CHECK(ic_apid_conn_read_key(x->conn, query, trans, &read_args));
  } else {
    ic_write_key_args_init(&write_args, sizeof write_args);
    write_args.kind = op == OP_UPDATE   ? IC_WRITE_KIND_UPDATE
                      : op == OP_DELETE ? IC_WRITE_KIND_DELETE
                                        : IC_WRITE_KIND_WRITE;
    write_args.program_on_insert = op == OP_WRITE_ON_INSERT;
    EX_CHECK(ic_apid_conn_write_key(x->conn, query, trans, &write_args));
  }
  EX_CHECK(ic_apid_conn_commit_transaction(x->conn, trans));
  while (!ic_apid_transaction_is_done(x->conn, trans))
    EX_CHECK(ic_apid_conn_flush(x->conn, 100, 1, NULL));
  state = ic_apid_transaction_state(x->conn, trans);
  error = ic_apid_query_error(x->conn, query);
  if (error == 0)
    error = ic_apid_transaction_error(x->conn, trans);
  EX_CHECK(ic_apid_conn_close_transaction(x->conn, trans));
  while (ic_apid_conn_get_next_executed_query(x->conn, &done))
    ;
  if (state == IC_COMMIT_STATE_COMMITTED && error == 0)
    return 0;
  return error != 0 ? error : IC_ERROR_INCONSISTENT_DATA;
}

/* Read row id, which must be there, with no program. */
static struct t1_row read_row(const struct ex *x, uint32_t id)
{
  struct t1_row key, row;
  bool found;

  ex_fill(&key, id, 0, 0, NULL);
  EX_CHECK(ic_apid_conn_read_committed(x->conn, x->rec,
                                       (const uint8_t *)&key, sizeof key,
                                       x->rec, (uint8_t *)&row, sizeof row,
                                       &found));
  ex_check(found, "the row is there");
  return row;
}

/* True if the row's name is text. */
static int name_is(const struct t1_row *row, const char *text)
{
  size_t len = strlen(text);

  return !(row->null_bits & EX_NAME_NULL) && row->name_len == len &&
         memcmp(row->name, text, len) == 0;
}

/* A condition for a scan: the row is one of this example's ten. */
static IC_PROGRAM_COND ours(const struct ex *x, IC_PROGRAM_BUILDER *b)
{
  IC_PROGRAM_VALUE id = ic_program_column(b, x->id);

  return ic_program_and(
      b,
      ic_program_compare(b, IC_CMP_GE, id, ic_program_integer(b, EX_FIRST)),
      ic_program_compare(b, IC_CMP_LT, id,
                         ic_program_integer(b, EX_FIRST + EX_ROWS)));
}

/* What a scan returned of this example's rows: a bit for each, by its
 * place, how many, and output 0 for each that had one. */
struct found {
  uint32_t seen;
  uint32_t count;
  uint32_t has_output;
  int64_t output[EX_ROWS];
};

/* Run a table scan with program, and print the ids as they come. */
static struct found scan_rows(const struct ex *x, const IC_PROGRAM *program,
                              const char *what)
{
  struct found f;
  struct t1_row row;
  IC_SCAN_ID scan;
  IC_SCAN_ARGS args;
  size_t len;
  bool more;
  uint32_t place;

  memset(&f, 0, sizeof f);
  EX_CHECK(ic_apid_scan_create(x->conn, x->table, x->rec, &scan));
  EX_CHECK(ic_apid_conn_set_scan_program(x->conn, scan, program));
  ic_scan_args_init(&args, sizeof args);
  EX_CHECK(ic_apid_conn_start_scan(x->conn, scan, &args));
  printf("   %s:", what);
  for (;;) {
    EX_CHECK(ic_apid_conn_next_row(x->conn, scan, &more));
    if (!more)
      break;
    memcpy(&row, ic_apid_scan_row(x->conn, scan, &len), sizeof row);
    printf(" %u", (unsigned)row.id);
    f.count++;
    if (row.id < EX_FIRST || row.id >= EX_FIRST + EX_ROWS)
      continue;
    place = row.id - EX_FIRST;
    f.seen |= 1u << place;
    if (ic_apid_scan_output(x->conn, scan, 0, &f.output[place]))
      f.has_output |= 1u << place;
  }
  printf("\n");
  EX_CHECK(ic_apid_scan_free(x->conn, scan));
  return f;
}

/* Exercise 1. Checks.
 *
 * A program's one condition says only that the row missed it (7500). A
 * check has a code of your own, a program may have several, and the
 * operation fails with the code of the first one its row does not get
 * past. */
static void checks(const struct ex *x)
{
  /* Who asks, how much to take, and what the update ends with. */
  static const struct {
    int64_t caller;
    int64_t amount;
    int32_t expected;
  } takes[3] = {{999, 5, EX_NOT_OURS},
                {EX_FIRST + 2, 50, EX_TOO_LITTLE},
                {EX_FIRST + 2, 5, 0}};
  IC_PROGRAM_BUILDER *b;
  IC_PROGRAM *take, *lenient, *strict;
  IC_PROGRAM_VALUE val, amount;
  IC_QUERY_ID query;
  struct t1_row row;
  int32_t ended;
  uint32_t n;

  printf("1. Checks\n");
  /* val = val - input 1: refused with 6001 unless code is input 0, and
   * with 6002 if val is below input 1. */
  EX_CHECK(ic_program_builder_create(x->table, &b));
  EX_CHECK(ic_program_refuse_unless(
      b,
      ic_program_compare(b, IC_CMP_EQ, ic_program_column(b, x->code),
                         ic_program_input(b, 0)),
      EX_NOT_OURS));
  val = ic_program_column(b, x->val);
  amount = ic_program_input(b, 1);
  EX_CHECK(ic_program_refuse_if(
      b, ic_program_compare(b, IC_CMP_LT, val, amount), EX_TOO_LITTLE));
  EX_CHECK(ic_program_assign(b, x->val,
                             ic_program_subtract(b, val, amount)));
  EX_CHECK(ic_program_builder_finish_no_condition(b, &take));
  ic_program_builder_free(b);

  /* Row 402: code 402, val 20. The attribute row holds the key alone,
   * which leaves val to the program. */
  EX_CHECK(
      ic_apid_query_create(x->conn, x->table, x->id_rec, x->id_rec, &query));
  EX_CHECK(ic_apid_query_set_program(x->conn, query, take));
  ex_fill(&row, EX_FIRST + 2, 0, 0, NULL);
  put_rows(x, query, &row);
  for (n = 0; n < 3; n++) {
    EX_CHECK(ic_apid_query_set_input(x->conn, query, 0, takes[n].caller));
    EX_CHECK(ic_apid_query_set_input(x->conn, query, 1, takes[n].amount));
    ended = run_query(x, query, OP_UPDATE);
    printf("   take %d as %d: %d\n", (int)takes[n].amount,
           (int)takes[n].caller, (int)ended);
    ex_check(ended == takes[n].expected, "6001, then 6002, then committed");
  }
  row = read_row(x, EX_FIRST + 2);
  ex_check(!(row.null_bits & EX_VAL_NULL) && row.val == 15,
           "only the third update took 5 from 20");
  EX_CHECK(ic_apid_query_free(x->conn, query));

  /* The two kinds differ for a NULL. Row 409 has val NULL, so neither
   * "val < 5" nor "val >= 5" is known to be true there. */
  EX_CHECK(ic_program_builder_create(x->table, &b));
  EX_CHECK(ic_program_refuse_if(
      b,
      ic_program_compare(b, IC_CMP_LT, ic_program_column(b, x->val),
                         ic_program_integer(b, 5)),
      EX_BELOW_FIVE));
  EX_CHECK(ic_program_builder_finish_no_condition(b, &lenient));
  ic_program_builder_free(b);

  EX_CHECK(ic_program_builder_create(x->table, &b));
  EX_CHECK(ic_program_refuse_unless(
      b,
      ic_program_compare(b, IC_CMP_GE, ic_program_column(b, x->val),
                         ic_program_integer(b, 5)),
      EX_NOT_FIVE));
  EX_CHECK(ic_program_builder_finish_no_condition(b, &strict));
  ic_program_builder_free(b);

  /* An update of the name, the new value in the attribute row. */
  EX_CHECK(ic_apid_query_create(x->conn, x->table, x->id_rec, x->name_rec,
                                &query));
  EX_CHECK(ic_apid_query_set_program(x->conn, query, lenient));
  ex_fill(&row, EX_NO_VAL, 0, 0, "lenient");
  put_rows(x, query, &row);
  ended = run_query(x, query, OP_UPDATE);
  printf("   val NULL, the lenient check: %d\n", (int)ended);
  ex_check(ended == 0, "refuse_if passes a NULL");

  EX_CHECK(ic_apid_query_set_program(x->conn, query, strict));
  ex_fill(&row, EX_NO_VAL, 0, 0, "strict");
  put_rows(x, query, &row);
  ended = run_query(x, query, OP_UPDATE);
  printf("   val NULL, the strict check: %d\n", (int)ended);
  ex_check(ended == EX_NOT_FIVE, "refuse_unless does not pass a NULL");

  row = read_row(x, EX_NO_VAL);
  ex_check(name_is(&row, "lenient"), "the first one renamed it");
  EX_CHECK(ic_apid_query_free(x->conn, query));
  ic_program_free(take);
  ic_program_free(lenient);
  ic_program_free(strict);
}

/* Exercise 2. Values and outputs.
 *
 * Arithmetic and bitwise values are worked out by the data node, and
 * an output gives a number back to the operation: here a read that asks
 * for no column at all but the key. */
static void values_and_outputs(const struct ex *x)
{
  static const int64_t expected[4] = {45, 403 % 7, 12, 225};
  IC_PROGRAM_BUILDER *b;
  IC_PROGRAM *program;
  IC_PROGRAM_VALUE val, id, two, sum;
  IC_QUERY_ID query;
  struct t1_row row;
  int64_t value;
  int32_t ended;
  uint32_t n;

  printf("2. Values and outputs\n");
  EX_CHECK(ic_program_builder_create(x->table, &b));
  val = ic_program_column(b, x->val);
  id = ic_program_column(b, x->id);
  two = ic_program_integer(b, 2);
  /* Output 0 = (val * 3 + 1) / 2, a division of integers. */
  sum = ic_program_add(
      b, ic_program_multiply(b, val, ic_program_integer(b, 3)),
      ic_program_integer(b, 1));
  EX_CHECK(ic_program_output(b, 0, ic_program_divide(b, sum, two)));
  /* Output 1 = id modulo input 0. */
  EX_CHECK(ic_program_output(
      b, 1, ic_program_remainder(b, id, ic_program_input(b, 0))));
  /* Output 2 = (id AND 15) shifted left by 2. */
  EX_CHECK(ic_program_output(
      b, 2,
      ic_program_shift_left(
          b, ic_program_bit_and(b, id, ic_program_integer(b, 15)), two)));
  /* Output 3 = val XOR 255. */
  EX_CHECK(ic_program_output(
      b, 3, ic_program_bit_xor(b, val, ic_program_integer(b, 255))));
  EX_CHECK(ic_program_builder_finish_no_condition(b, &program));
  ic_program_builder_free(b);

  /* Row 403: val 30. */
  EX_CHECK(
      ic_apid_query_create(x->conn, x->table, x->id_rec, x->id_rec, &query));
  EX_CHECK(ic_apid_query_set_program(x->conn, query, program));
  EX_CHECK(ic_apid_query_set_input(x->conn, query, 0, 7));
  ex_fill(&row, EX_FIRST + 3, 0, 0, NULL);
  put_rows(x, query, &row);
  ended = run_query(x, query, OP_READ);
  ex_check(ended == 0, "the read succeeds");
  printf("   row 403, outputs 0 to 3:");
  for (n = 0; n < 4; n++) {
    ex_check(ic_apid_query_output(x->conn, query, n, &value) &&
                 value == expected[n],
             "45, 4, 12 and 225");
    printf(" %lld", (long long)value);
  }
  printf("\n");
  ex_check(!ic_apid_query_output(x->conn, query, 4, &value),
           "none for an output the program has not");

  /* A NULL is no output: on row 409, whose val is NULL, the program
   * fails with 878. Test with ic_program_is_null in a condition where
   * it may be. */
  ex_fill(&row, EX_NO_VAL, 0, 0, NULL);
  put_rows(x, query, &row);
  ended = run_query(x, query, OP_READ);
  printf("   row 409, val NULL: %d\n", (int)ended);
  ex_check(ended == 878, "a NULL output fails with 878");
  EX_CHECK(ic_apid_query_free(x->conn, query));
  ic_program_free(program);
}

/* A filter: this example's rows whose name is, or with negate is not,
 * like the pattern. */
static IC_PROGRAM *name_filter(const struct ex *x, const char *pattern,
                               int negate)
{
  IC_PROGRAM_BUILDER *b;
  IC_PROGRAM *program;
  IC_PROGRAM_VALUE name;
  IC_PROGRAM_COND match;
  const uint8_t *bytes = (const uint8_t *)pattern;

  EX_CHECK(ic_program_builder_create(x->table, &b));
  name = ic_program_column(b, x->name);
  match = negate ? ic_program_not_like(b, name, bytes, strlen(pattern))
                 : ic_program_like(b, name, bytes, strlen(pattern));
  EX_CHECK(ic_program_builder_finish(b, ic_program_and(b, ours(x, b), match),
                                     &program));
  ic_program_builder_free(b);
  return program;
}

/* Exercise 3. Patterns.
 *
 * ic_program_like is SQL's LIKE, matched in the data node, so the rows
 * that do not match never travel. */
static void patterns(const struct ex *x)
{
  IC_PROGRAM *pears = name_filter(x, "pear%", 0);
  IC_PROGRAM *not_pears = name_filter(x, "pear%", 1);
  /* '_' is exactly one character: 'apple 2' and no other. */
  IC_PROGRAM *apple_two = name_filter(x, "a____ 2", 0);
  struct found f;

  printf("3. Patterns\n");
  f = scan_rows(x, pears, "name LIKE 'pear%'");
  /* Exercise 1 renamed row 409 to 'lenient'. */
  ex_check(f.count == 4 && f.seen == 0x0AA, "the four pears");
  f = scan_rows(x, not_pears, "name NOT LIKE 'pear%'");
  /* Row 408, whose name is NULL, is found by neither. */
  ex_check(f.count == 5 && f.seen == 0x255,
           "the apples and 'lenient', and not the NULL name");
  f = scan_rows(x, apple_two, "name LIKE 'a____ 2'");
  ex_check(f.count == 1 && f.seen == 0x004, "row 402 alone");
  ic_program_free(pears);
  ic_program_free(not_pears);
  ic_program_free(apple_two);
}

/* Exercise 4. A scan's outputs, and ic_program_stop_after.
 *
 * The outputs are read for each row. With a stop condition the data
 * node reads a fragment no further than the first row that passes the
 * filter and has the condition true. */
static void scan_outputs_and_stop(const struct ex *x)
{
  IC_PROGRAM_BUILDER *b;
  IC_PROGRAM *doubled, *first_only;
  IC_PROGRAM_VALUE val;
  IC_PROGRAM_COND top;
  struct found f;
  uint32_t place;
  int64_t expected;

  printf("4. A scan's outputs, and stop_after\n");
  /* This example's rows with a val, and output 0 = val * 2. The filter
   * keeps the NULL val out, which would be no output. */
  EX_CHECK(ic_program_builder_create(x->table, &b));
  val = ic_program_column(b, x->val);
  top = ic_program_and(b, ours(x, b), ic_program_is_not_null(b, val));
  EX_CHECK(ic_program_output(
      b, 0, ic_program_multiply(b, val, ic_program_integer(b, 2))));
  EX_CHECK(ic_program_builder_finish(b, top, &doubled));
  ic_program_builder_free(b);

  f = scan_rows(x, doubled, "the rows with a val");
  ex_check(f.count == 9 && f.seen == 0x1FF, "nine rows have a val");
  printf("   val * 2 of each:");
  for (place = 0; place < 9; place++) {
    /* Exercise 1 took 5 from row 402's val: it is 15, the others ten
     * times their place. */
    expected = place == 2 ? 30 : (int64_t)place * 20;
    ex_check((f.has_output & (1u << place)) && f.output[place] == expected,
             "output 0 is twice the row's val");
    printf(" %lld", (long long)f.output[place]);
  }
  printf("\n");

  /* The same filter, stopping after any row with val >= 0, which is
   * every row it passes: each fragment gives its first such row and is
   * read no further. It stops a fragment, not the scan, so there are as
   * many rows as fragments holding one of ours. */
  EX_CHECK(ic_program_builder_create(x->table, &b));
  val = ic_program_column(b, x->val);
  top = ic_program_and(b, ours(x, b), ic_program_is_not_null(b, val));
  EX_CHECK(ic_program_stop_after(
      b, ic_program_compare(b, IC_CMP_GE, val, ic_program_integer(b, 0))));
  EX_CHECK(ic_program_builder_finish(b, top, &first_only));
  ic_program_builder_free(b);
  ex_check(ic_program_stops(first_only), "the program says it stops");

  f = scan_rows(x, first_only, "stop_after, one row for each fragment");
  printf("   %u of the 9 rows\n", (unsigned)f.count);
  /* With every row in a fragment of its own it would be all nine. */
  ex_check(f.count >= 1 && f.count <= 9, "no more rows than without it");
  ic_program_free(doubled);
  ic_program_free(first_only);
}

/* Delete exercise 5's row; its absence is no failure. */
static void delete_counter(const struct ex *x)
{
  struct t1_row key;
  int32_t ret;

  ex_fill(&key, EX_COUNTER, 0, 0, NULL);
  ret = ic_apid_conn_write(x->conn, IC_WRITE_KIND_DELETE, x->rec,
                           (const uint8_t *)&key, sizeof key, x->rec,
                           (const uint8_t *)&key, sizeof key);
  if (ret != 0 && ret != IC_NDB_ERROR_NO_SUCH_ROW)
    ex_fail("the delete of row 420", ret);
}

/* Exercise 5. A program on a write.
 *
 * A write updates the row if it is there and inserts it if it is not.
 * With program_on_insert the program runs on the inserted row too, and
 * ic_program_inserts tells it which it is on. */
static void program_on_a_write(const struct ex *x)
{
  IC_PROGRAM_BUILDER *b;
  IC_PROGRAM *counter;
  IC_PROGRAM_VALUE val, step;
  IC_PROGRAM_COND is_new;
  IC_QUERY_ID query;
  struct t1_row row;
  size_t len;
  int32_t ended;
  uint32_t n;

  printf("5. A program on a write\n");
  /* A counter that starts at its first step: val = input 0 on a new
   * row, val + input 0 on one that was there. */
  EX_CHECK(ic_program_builder_create(x->table, &b));
  val = ic_program_column(b, x->val);
  step = ic_program_input(b, 0);
  is_new = ic_program_inserts(b);
  EX_CHECK(ic_program_assign_if(b, x->val, step, is_new));
  EX_CHECK(ic_program_assign_if(b, x->val, ic_program_add(b, val, step),
                                ic_program_not(b, is_new)));
  EX_CHECK(ic_program_builder_finish_no_condition(b, &counter));
  ic_program_builder_free(b);

  /* The write's own row holds the key and code, which is NOT NULL with
   * no default, and leaves val to the program. val is read back after. */
  EX_CHECK(ic_apid_query_create(x->conn, x->table, x->id_rec, x->key_code,
                                &query));
  EX_CHECK(ic_apid_query_set_program(x->conn, query, counter));
  EX_CHECK(ic_apid_query_set_reads_after(x->conn, query, x->val_rec));
  EX_CHECK(ic_apid_query_set_input(x->conn, query, 0, 5));
  ex_fill(&row, EX_COUNTER, 0, EX_COUNTER, NULL);
  put_rows(x, query, &row);

  /* Without program_on_insert the program is left out where the write
   * inserts: the row is made of the write's values alone, val NULL. */
  delete_counter(x);
  ended = run_query(x, query, OP_WRITE);
  ex_check(ended == 0, "the write inserts");
  row = read_row(x, EX_COUNTER);
  ex_print("   no program_on_insert, the row made", &row);
  ex_check(row.null_bits & EX_VAL_NULL,
           "the program did not run on the insert");

  /* With it: 5 on the row the first write makes, then 10 and 15 on the
   * row the next two find. */
  delete_counter(x);
  for (n = 1; n <= 3; n++) {
    ended = run_query(x, query, OP_WRITE_ON_INSERT);
    ex_check(ended == 0, "the write succeeds");
    memcpy(&row, ic_apid_query_after_row(x->conn, query, &len), sizeof row);
    ex_check(!(row.null_bits & EX_VAL_NULL) && row.val == 5 * (int32_t)n,
             "5, then 10, then 15");
    printf("   program_on_insert, val read back: %d\n", (int)row.val);
  }
  EX_CHECK(ic_apid_query_free(x->conn, query));
  ic_program_free(counter);
}

/* Exercise 6. Instructions.
 *
 * What a condition cannot say is written an instruction at a time:
 * eight registers, 0 to 7, labels, and jumps. A jump to a label placed
 * before it is a loop. */
static void instructions(const struct ex *x)
{
  static const struct {
    uint32_t id;
    int32_t expected;
  } reads[3] = {{EX_FIRST + 4, 0},
                {EX_FIRST + 1, EX_THAT_NAME},
                {EX_NO_NAME, EX_NAMELESS}};
  /* 'apple 4' is 7 bytes, and 'a' is 97. */
  static const int64_t expected[3] = {5050, 7, 97};
  IC_INSTRUCTION_BUILDER *b;
  IC_PROGRAM *program;
  IC_PROGRAM_LABEL again, done, that, nameless;
  IC_QUERY_ID query;
  struct t1_row row, that_name;
  int64_t value;
  int32_t ended;
  uint32_t n, out;

  printf("6. Instructions\n");
  /* The name the program refuses, in a row filled as one to write. */
  ex_fill(&that_name, 0, 0, 0, "pear 1");

  EX_CHECK(ic_instructions_create(x->table, &b));
  again = ic_instructions_label(b);
  done = ic_instructions_label(b);
  that = ic_instructions_label(b);
  nameless = ic_instructions_label(b);
  /* A column compared where it lies, a string that no register holds:
   * refuse the row named 'pear 1' with 6010. */
  ic_instructions_jump_if_column(b, IC_CMP_EQ, x->name, x->name_rec,
                                 (const uint8_t *)&that_name,
                                 sizeof that_name, that);
  /* The name read whole into memory at place 0: r4 = how many bytes,
   * NULL for a NULL name, which is refused with 6011. Its bytes stand
   * 4 bytes after the place, the length byte of a VARCHAR first. */
  ic_instructions_set_integer(b, 3, 0);
  ic_instructions_read_column_to_memory(b, x->name, 3, 4);
  ic_instructions_jump_if_null(b, 4, nameless);
  ic_instructions_load(b, IC_MEMORY_U8, 5, 4); /* r5 = the length byte */
  ic_instructions_load(b, IC_MEMORY_U8, 6, 5); /* r6 = the first character */

  /* A loop: r1 = 1 + 2 + ... + input 0. */
  ic_instructions_read_input(b, 0, 0);  /* r0 = how far */
  ic_instructions_set_integer(b, 1, 0); /* r1 = the sum */
  ic_instructions_set_integer(b, 2, 0); /* r2 = the turns done */
  ic_instructions_place(b, again);
  ic_instructions_jump_if(b, IC_CMP_GE, 2, 0, done);
  ic_instructions_add_integer(b, 2, 2, 1);
  ic_instructions_add(b, 1, 1, 2);
  ic_instructions_jump(b, again); /* backwards */
  ic_instructions_place(b, done);
  /* Every output on every way through that accepts. */
  ic_instructions_write_output(b, 0, 1);
  ic_instructions_write_output(b, 1, 5);
  ic_instructions_write_output(b, 2, 6);
  ic_instructions_accept(b);
  ic_instructions_place(b, that);
  ic_instructions_refuse_with(b, EX_THAT_NAME);
  ic_instructions_place(b, nameless);
  ic_instructions_refuse_with(b, EX_NAMELESS);
  /* The finish says what any step above got wrong, so they need no
   * check each. */
  EX_CHECK(ic_instructions_finish(b, &program));
  ic_instructions_free(b);

  EX_CHECK(
      ic_apid_query_create(x->conn, x->table, x->id_rec, x->id_rec, &query));
  EX_CHECK(ic_apid_query_set_program(x->conn, query, program));
  EX_CHECK(ic_apid_query_set_input(x->conn, query, 0, 100));
  for (n = 0; n < 3; n++) {
    ex_fill(&row, reads[n].id, 0, 0, NULL);
    put_rows(x, query, &row);
    ended = run_query(x, query, OP_READ);
    ex_check(ended == reads[n].expected, "accepted, then 6010, then 6011");
    if (ended != 0) {
      printf("   row %u: refused with %d\n", (unsigned)reads[n].id,
             (int)ended);
      continue;
    }
    printf("   row %u: the sum to 100, the name's length and its first "
           "character:",
           (unsigned)reads[n].id);
    for (out = 0; out < 3; out++) {
      ex_check(ic_apid_query_output(x->conn, query, out, &value) &&
                   value == expected[out],
               "5050, 7 and 97");
      printf(" %lld", (long long)value);
    }
    printf("\n");
  }
  EX_CHECK(ic_apid_query_free(x->conn, query));
  ic_program_free(program);
}

/* Exercise 7. Through a unique index.
 *
 * A read, an update and a delete through a unique index take a program
 * as those by primary key do: the row is found by its unique key, here
 * code, and the program runs on it. A write through an index takes
 * none, with a program or without. */
static void through_a_unique_index(const struct ex *x)
{
  static const struct {
    int64_t input;
    int32_t expected;
  } takes[2] = {{500, EX_TOO_LITTLE}, {8, 0}},
    deletes[2] = {{14, IC_NDB_ERROR_CONDITION}, {15, 0}};
  IC_INDEX_DEF *index;
  IC_RECORD *code_rec;
  IC_PROGRAM_BUILDER *b;
  IC_PROGRAM *take, *unchanged;
  IC_PROGRAM_VALUE val, amount;
  IC_QUERY_ID query;
  struct t1_row row, key;
  size_t len;
  int64_t was;
  int32_t ended;
  uint32_t n;
  bool found;

  printf("7. Through a unique index\n");
  /* A MySQL server names the hash index of UNIQUE KEY t1_code
   * t1_code$unique. The key row of a query through it holds code. */
  EX_CHECK(ic_apid_conn_index_bind(x->conn, EX_DB, EX_INDEX, EX_TABLE,
                                   &index));
  code_rec = ex_code_record(x->table);

  /* val = val - input 0, refused with 6002 if val is below input 0;
   * output 0 is val as it was. */
  EX_CHECK(ic_program_builder_create(x->table, &b));
  val = ic_program_column(b, x->val);
  amount = ic_program_input(b, 0);
  EX_CHECK(ic_program_refuse_if(
      b, ic_program_compare(b, IC_CMP_LT, val, amount), EX_TOO_LITTLE));
  EX_CHECK(ic_program_output(b, 0, val));
  EX_CHECK(ic_program_assign(b, x->val,
                             ic_program_subtract(b, val, amount)));
  EX_CHECK(ic_program_builder_finish_no_condition(b, &take));
  ic_program_builder_free(b);

  /* The condition val = input 0. */
  EX_CHECK(ic_program_builder_create(x->table, &b));
  EX_CHECK(ic_program_builder_finish(
      b,
      ic_program_compare(b, IC_CMP_EQ, ic_program_column(b, x->val),
                         ic_program_input(b, 0)),
      &unchanged));
  ic_program_builder_free(b);

  /* An update of the row whose code is 405, which has val 50: its name
   * from the attribute row, its val from the program, read back
   * after. */
  EX_CHECK(ic_apid_query_create_unique(x->conn, index, code_rec, x->name_rec,
                                       &query));
  EX_CHECK(ic_apid_query_set_program(x->conn, query, take));
  EX_CHECK(ic_apid_query_set_reads_after(x->conn, query, x->val_rec));
  ex_fill(&row, 0, 0, EX_FIRST + 5, "taken");
  put_rows(x, query, &row);
  for (n = 0; n < 2; n++) {
    EX_CHECK(ic_apid_query_set_input(x->conn, query, 0, takes[n].input));
    ended = run_query(x, query, OP_UPDATE);
    printf("   by code 405, take %d: %d\n", (int)takes[n].input, (int)ended);
    ex_check(ended == takes[n].expected, "6002, then committed");
  }
  ex_check(ic_apid_query_output(x->conn, query, 0, &was) && was == 50,
           "val was 50");
  memcpy(&row, ic_apid_query_after_row(x->conn, query, &len), sizeof row);
  ex_check(!(row.null_bits & EX_VAL_NULL) && row.val == 42, "and is 42");
  printf("   val was %lld, and is %d\n", (long long)was, (int)row.val);
  row = read_row(x, EX_FIRST + 5);
  ex_check(!(row.null_bits & EX_VAL_NULL) && row.val == 42 &&
               name_is(&row, "taken"),
           "the row has both the program's val and the update's name");

  /* A delete of the row whose code is 420, exercise 5's, only while its
   * val is still what was read: 15. A missed condition is 7500 where
   * the operation aborts on error, as a delete does unless told not
   * to. */
  EX_CHECK(ic_apid_query_set_program(x->conn, query, unchanged));
  EX_CHECK(ic_apid_query_set_reads_after(x->conn, query, NULL));
  ex_fill(&row, 0, 0, EX_COUNTER, NULL);
  put_rows(x, query, &row);
  for (n = 0; n < 2; n++) {
    EX_CHECK(ic_apid_query_set_input(x->conn, query, 0, deletes[n].input));
    ended = run_query(x, query, OP_DELETE);
    printf("   by code 420, delete if val is %d: %d\n",
           (int)deletes[n].input, (int)ended);
    ex_check(ended == deletes[n].expected, "7500, then committed");
  }
  ex_fill(&key, EX_COUNTER, 0, 0, NULL);
  EX_CHECK(ic_apid_conn_read_committed(x->conn, x->rec,
                                       (const uint8_t *)&key, sizeof key,
                                       x->rec, (uint8_t *)&row, sizeof row,
                                       &found));
  ex_check(!found, "row 420 is gone");

  EX_CHECK(ic_apid_query_free(x->conn, query));
  ic_program_free(take);
  ic_program_free(unchanged);
  ic_record_free(code_rec);
  ic_index_def_free(index);
}

int main(int argc, char **argv)
{
  struct ex x;
  IC_APID_GLOBAL *global = ex_connect(argc, argv, "ex_programs", &x.conn);

  EX_CHECK(ic_apid_conn_table_bind(x.conn, EX_DB, EX_TABLE, &x.table));
  x.id = ex_field(x.table, "id");
  x.val = ex_field(x.table, "val");
  x.code = ex_field(x.table, "code");
  x.name = ex_field(x.table, "name");
  x.rec = ex_t1_record(x.table, 0);
  x.id_rec = plain_record(x.table, 0);
  x.key_code = plain_record(x.table, 1);
  x.name_rec = ex_one_field_record(x.table, "name");
  x.val_rec = ex_one_field_record(x.table, "val");
  write_rows(&x);

  /* Exercises 3 and 4 count on what 1 left in rows 402 and 409, and 7
   * on the row 5 left. */
  checks(&x);
  values_and_outputs(&x);
  patterns(&x);
  scan_outputs_and_stop(&x);
  program_on_a_write(&x);
  instructions(&x);
  through_a_unique_index(&x);

  ic_record_free(x.val_rec);
  ic_record_free(x.name_rec);
  ic_record_free(x.key_code);
  ic_record_free(x.id_rec);
  ic_record_free(x.rec);
  ic_table_def_free(x.table);
  ic_apid_conn_free(x.conn);
  ic_apid_global_free(global);
  printf("programs: all checks passed\n");
  return 0;
}

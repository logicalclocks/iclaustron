// Copyright (c) 2026 Hopsworks and/or its affiliates.
// Licensed under the MIT License. See LICENSE in the repository root.

//! Programs: conditions and assignments that run in the data node on
//! the row it holds, as a scan's filter or as a key operation's
//! condition and the updates it works out from the row
//! (doc/rust/04-api-design.md, "Conditions and assignments"). New: the
//! C declared `IC_WHERE_CONDITION` and `IC_CONDITIONAL_ASSIGNMENT` and
//! built neither.
//!
//! **Built bottom-up, compiled whole.** A [`ProgramBuilder`] over a
//! table hands out a [`Value`] for each column, constant, integer, input
//! and sum, and a [`Cond`] for each comparison and NULL test and for each
//! AND, OR and NOT joining them. [`ProgramBuilder::finish`] compiles the
//! tree under the top condition, with the assignments, into a
//! [`Program`], made once and run by any number of operations. What
//! cannot be compiled is kept as the builder's error until then, so a
//! condition is built without a check at every step.
//!
//! **How a condition is compiled.** Each NOT is taken down to the terms
//! by De Morgan's laws, a comparison turned into its opposite and IS
//! NULL into IS NOT NULL. SQL's logic allows it: the opposite of a
//! comparison with a NULL is unknown too. What is left is ANDs and ORs of
//! terms, and a row passes only when the whole is true, so each term
//! need only be told true from not true, unknown going with false.
//! Nested ANDs and ORs are flattened, and each term becomes a jump: in an
//! AND to the refusal when it is not true, in an OR to the acceptance
//! when it is, as MySQL's programs have them (chapter 05 §9.6).
//!
//! - A column compared with a constant is a column test, and so is a
//!   column compared with a column, both of one type (chapter 05 §9.3).
//!   A NULL makes the test jump to the refusal, or go on, by its rule.
//! - Inputs, integers and sums are worked out in registers, a column
//!   read into one where it meets them. Only integer columns go into
//!   registers. A register that may be NULL is tested first, since a
//!   comparison with a NULL register fails the program (878).
//! - IS NULL and IS NOT NULL test a column alone, or a register; of a
//!   value that cannot be NULL the answer is known before the row is.
//!
//! **Assignments** come after the condition. A constant from a row is
//! written after the program, as a write sends it, whatever its type. A
//! value worked out in registers, or a constant assigned only when a
//! condition of its own holds, is written from a register, into an
//! integer column of 32 or 64 bits; the data node cuts a value to the
//! column's size.
//!
//! **Registers** are taken for a term or an assignment while it is
//! worked out, and given back after it: more than eight at once is
//! `IC_ERROR_CONDITION_TOO_COMPLEX`.
//!
//! **The refusal's code** is set as the program goes out with an
//! operation: 626 where a missed condition is not to abort, 7500 where
//! it is (chapter 05 §9.4).
//!
//! **Checks** are conditions with refusal codes of the application's
//! own, 6000 to 6999, so that a failed operation says which of them the
//! row missed. They come first, in the order given, each jumping to a
//! `REFUSE` of its own when it is not true; those stand after the rest
//! of the program, so every jump still goes forward. A check's code is
//! not changed as the program goes out: the operation fails with it
//! whatever its abort option, which alone decides whether the
//! transaction goes with it. A scan would end on such a code, so a
//! program with checks runs on key operations only.

use std::sync::Arc;

use ic_port::err;
use ic_port::IcError;
use ic_signals::column_header;
use ic_signals::interp;
use ic_signals::interp::BitOp;
use ic_signals::interp::ColumnCmp;
use ic_signals::interp::Label;
use ic_signals::interp::MathOp;
use ic_signals::interp::NullRule;
use ic_signals::interp::ProgramWriter;
use ic_signals::interp::RegCmp;
use ic_signals::table_props;
use ic_signals::table_props::ColumnProps;

use crate::dict_cache::TableDef;
use crate::record::Record;
use crate::row_codec;

/// The inputs an operation gives its program, each a signed integer of
/// 64 bits.
pub const IC_PROGRAM_INPUTS: u32 = interp::IC_INTERP_INPUTS;
/// The outputs a program may give its operation.
pub const IC_PROGRAM_OUTPUTS: u32 = interp::IC_INTERP_OUTPUTS;
/// What a write's program finds as the operation's type when the row
/// was there, and what an update's does.
pub const IC_OP_TYPE_UPDATE: i64 = 1;
/// What a write's program finds as the operation's type when the row
/// is new (`WriteKeyArgs::program_on_insert`).
pub const IC_OP_TYPE_INSERT: i64 = 2;

/// The longest program, in words: the data node takes a column section
/// of fewer than 32 768 words in all.
pub(crate) const IC_MAX_PROGRAM_WORDS: usize = 32_000;
/// The most terms a condition may come to once flattened.
const IC_MAX_TERMS: usize = 16_384;
/// How deep values may nest in values, and ANDs in ORs.
const IC_MAX_DEPTH: u32 = 64;

/// How a comparison compares its first value with its second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
  /// Equal.
  Eq,
  /// Not equal.
  Ne,
  /// Less.
  Lt,
  /// Less or equal.
  Le,
  /// Greater.
  Gt,
  /// Greater or equal.
  Ge,
}

/// What a test of a BIT column's bits against a mask asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitTest {
  /// Every bit of the mask is set in the column.
  AllSet,
  /// Some bit of the mask is not set in the column.
  NotAllSet,
  /// No bit of the mask is set in the column.
  NoneSet,
  /// Some bit of the mask is set in the column.
  AnySet,
}

impl BitTest {
  /// The test that is true exactly when this one is false; with a
  /// NULL both are unknown.
  fn negated(self) -> BitTest {
    match self {
      BitTest::AllSet => BitTest::NotAllSet,
      BitTest::NotAllSet => BitTest::AllSet,
      BitTest::NoneSet => BitTest::AnySet,
      BitTest::AnySet => BitTest::NoneSet,
    }
  }

  pub(crate) fn column_cmp(self) -> ColumnCmp {
    match self {
      BitTest::AllSet => ColumnCmp::AllSet,
      BitTest::NotAllSet => ColumnCmp::NotAllSet,
      BitTest::NoneSet => ColumnCmp::NoneSet,
      BitTest::AnySet => ColumnCmp::AnySet,
    }
  }
}

impl Cmp {
  /// The comparison that is true exactly when this one is false; with
  /// a NULL both are unknown.
  fn negated(self) -> Cmp {
    match self {
      Cmp::Eq => Cmp::Ne,
      Cmp::Ne => Cmp::Eq,
      Cmp::Lt => Cmp::Ge,
      Cmp::Le => Cmp::Gt,
      Cmp::Gt => Cmp::Le,
      Cmp::Ge => Cmp::Lt,
    }
  }

  /// The comparison with its values the other way round: a < b is
  /// b > a.
  pub(crate) fn swapped(self) -> Cmp {
    match self {
      Cmp::Eq => Cmp::Eq,
      Cmp::Ne => Cmp::Ne,
      Cmp::Lt => Cmp::Gt,
      Cmp::Le => Cmp::Ge,
      Cmp::Gt => Cmp::Lt,
      Cmp::Ge => Cmp::Le,
    }
  }

  pub(crate) fn column_cmp(self) -> ColumnCmp {
    match self {
      Cmp::Eq => ColumnCmp::Eq,
      Cmp::Ne => ColumnCmp::Ne,
      Cmp::Lt => ColumnCmp::Lt,
      Cmp::Le => ColumnCmp::Le,
      Cmp::Gt => ColumnCmp::Gt,
      Cmp::Ge => ColumnCmp::Ge,
    }
  }

  pub(crate) fn reg_cmp(self) -> RegCmp {
    match self {
      Cmp::Eq => RegCmp::Eq,
      Cmp::Ne => RegCmp::Ne,
      Cmp::Lt => RegCmp::Lt,
      Cmp::Le => RegCmp::Le,
      Cmp::Gt => RegCmp::Gt,
      Cmp::Ge => RegCmp::Ge,
    }
  }
}

/// A value of a [`ProgramBuilder`], good only in the builder that made
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value(u32);

impl Value {
  /// The id as a word, for a language binding.
  pub fn as_u32(&self) -> u32 {
    self.0
  }

  /// A value from its word, as a binding hands it back; one its builder
  /// did not make fails the builder's finish.
  pub fn from_u32(word: u32) -> Value {
    Value(word)
  }
}

/// A condition of a [`ProgramBuilder`], good only in the builder that
/// made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cond(u32);

impl Cond {
  /// The id as a word, for a language binding.
  pub fn as_u32(&self) -> u32 {
    self.0
  }

  /// A condition from its word, as a binding hands it back; one its
  /// builder did not make fails the builder's finish.
  pub fn from_u32(word: u32) -> Cond {
    Cond(word)
  }
}

#[derive(Debug)]
enum ValueNode {
  /// The row's value of a column.
  Column(u32),
  /// A constant: the column whose type it has, and its bytes as that
  /// column's are sent; none for NULL.
  Constant {
    column: u32,
    bytes: Option<Vec<u8>>,
  },
  Integer(i64),
  Input(u32),
  /// The type of the operation the program runs for.
  OpType,
  Add(Value, Value),
  Subtract(Value, Value),
  Math(MathOp, Value, Value),
  Bits(BitOp, Value, Value),
  BitNot(Value),
}

#[derive(Debug)]
enum CondNode {
  Compare(Cmp, Value, Value),
  IsNull(Value),
  IsNotNull(Value),
  /// A column and the pattern it is to match, one of the builder's.
  Like(Value, u32),
  /// A BIT column and the mask its bits are tested against.
  BitTest(BitTest, Value, Value),
  And(Cond, Cond),
  Or(Cond, Cond),
  Not(Cond),
}

#[derive(Debug)]
struct Assignment {
  column: u32,
  value: Value,
  /// Assigned only when this is true.
  condition: Option<Cond>,
}

/// A condition of a row, and the code of the application's own the
/// program refuses with: where the condition is true (`when`), or
/// where it is not.
#[derive(Debug)]
struct Check {
  condition: Cond,
  code: u16,
  when: bool,
}

/// A condition and assignments being built over a table, compiled by
/// [`finish`](Self::finish).
///
/// ```no_run
/// # use std::sync::Arc;
/// # use ic_apid::dict_cache::TableDef;
/// # use ic_apid::program::Cmp;
/// # use ic_apid::program::ProgramBuilder;
/// # use ic_apid::record::Record;
/// # fn f(table: &Arc<TableDef>, rec: &Record, row: &[u8], val: u32)
/// #   -> Result<(), ic_port::IcError> {
/// // val > (val in row) AND val < input 0
/// let mut b = ProgramBuilder::new(table);
/// let column = b.column(val);
/// let low = b.constant(rec, row, val);
/// let high = b.input(0);
/// let above = b.compare(Cmp::Gt, column, low);
/// let below = b.compare(Cmp::Lt, column, high);
/// let both = b.and(above, below);
/// let _program = b.finish(Some(both))?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct ProgramBuilder {
  table: Arc<TableDef>,
  values: Vec<ValueNode>,
  conds: Vec<CondNode>,
  /// The patterns of the LIKEs.
  patterns: Vec<Vec<u8>>,
  assignments: Vec<Assignment>,
  checks: Vec<Check>,
  /// Where a scan stops in a fragment.
  stop: Option<Cond>,
  /// The outputs and the values they are given.
  outputs: Vec<(u32, Value)>,
  error: Option<IcError>,
}

impl ProgramBuilder {
  /// An empty builder over `table`.
  pub fn new(table: &Arc<TableDef>) -> ProgramBuilder {
    ProgramBuilder {
      table: Arc::clone(table),
      values: Vec::new(),
      conds: Vec::new(),
      patterns: Vec::new(),
      assignments: Vec::new(),
      checks: Vec::new(),
      stop: None,
      outputs: Vec::new(),
      error: None,
    }
  }

  /// The table the program is for.
  pub fn table(&self) -> &Arc<TableDef> {
    &self.table
  }

  /// The row's value of column `id`.
  pub fn column(&mut self, id: u32) -> Value {
    if self.table.field(id).is_none() {
      self.fail(err::IC_ERROR_NO_SUCH_FIELD);
    }
    self.push_value(ValueNode::Column(id))
  }

  /// The value of column `id` in `row`, a row laid out by `rec`, a
  /// record over the builder's table. It is copied now, and has that
  /// column's type; a NULL there is a NULL constant.
  pub fn constant(&mut self, rec: &Record, row: &[u8], id: u32) -> Value {
    let bytes = match self.constant_bytes(rec, row, id) {
      Ok(bytes) => bytes,
      Err(e) => {
        self.fail(e.code);
        None
      }
    };
    self.push_value(ValueNode::Constant { column: id, bytes })
  }

  /// An integer, as a sum adds it or a register holds it.
  pub fn integer(&mut self, value: i64) -> Value {
    self.push_value(ValueNode::Integer(value))
  }

  /// Input `input`, 0 to 15, which each operation sets: a signed
  /// integer.
  pub fn input(&mut self, input: u32) -> Value {
    if input >= IC_PROGRAM_INPUTS {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
    }
    self.push_value(ValueNode::Input(input))
  }

  /// `a + b`, NULL if either is.
  pub fn add(&mut self, a: Value, b: Value) -> Value {
    self.check_value(a);
    self.check_value(b);
    self.push_value(ValueNode::Add(a, b))
  }

  /// `a − b`, NULL if either is.
  pub fn subtract(&mut self, a: Value, b: Value) -> Value {
    self.check_value(a);
    self.check_value(b);
    self.push_value(ValueNode::Subtract(a, b))
  }

  /// `a × b`, NULL if either is. A product that does not fit 64 bits
  /// fails the operation (854).
  pub fn multiply(&mut self, a: Value, b: Value) -> Value {
    self.push_math(MathOp::Multiply, a, b)
  }

  /// `a ÷ b`, what is over dropped, NULL if either is. A divisor of 0
  /// fails the finish where it is an integer, and the operation where
  /// it is a value (887).
  pub fn divide(&mut self, a: Value, b: Value) -> Value {
    self.push_math(MathOp::Divide, a, b)
  }

  /// What is over of `a ÷ b`, with `a`'s sign, NULL if either is. A
  /// divisor of 0 fails as [`divide`](Self::divide)'s does.
  pub fn remainder(&mut self, a: Value, b: Value) -> Value {
    self.push_math(MathOp::Remainder, a, b)
  }

  fn push_math(&mut self, op: MathOp, a: Value, b: Value) -> Value {
    self.check_value(a);
    self.check_value(b);
    self.push_value(ValueNode::Math(op, a, b))
  }

  /// `a AND b`, bit by bit, NULL if either is. The bitwise values are
  /// of integers of 64 bits, as the sums are.
  pub fn bit_and(&mut self, a: Value, b: Value) -> Value {
    self.push_bits(BitOp::And, a, b)
  }

  /// `a OR b`, bit by bit, NULL if either is.
  pub fn bit_or(&mut self, a: Value, b: Value) -> Value {
    self.push_bits(BitOp::Or, a, b)
  }

  /// `a XOR b`, bit by bit, NULL if either is.
  pub fn bit_xor(&mut self, a: Value, b: Value) -> Value {
    self.push_bits(BitOp::Xor, a, b)
  }

  /// `a` with every bit inverted, NULL if it is.
  pub fn bit_not(&mut self, a: Value) -> Value {
    self.check_value(a);
    self.push_value(ValueNode::BitNot(a))
  }

  /// `a` shifted left by `count` bits, NULL if either is. The count is
  /// 0 to 63: an integer beyond fails the finish, and a value beyond
  /// fails the operation (891).
  pub fn shift_left(&mut self, a: Value, count: Value) -> Value {
    self.push_bits(BitOp::ShiftLeft, a, count)
  }

  /// `a` shifted right by `count` bits, 0 to 63, NULL if either is. A
  /// signed value keeps its sign; one of an unsigned column is filled
  /// with zeros.
  pub fn shift_right(&mut self, a: Value, count: Value) -> Value {
    self.push_bits(BitOp::ShiftRight, a, count)
  }

  fn push_bits(&mut self, op: BitOp, a: Value, b: Value) -> Value {
    self.check_value(a);
    self.check_value(b);
    self.push_value(ValueNode::Bits(op, a, b))
  }

  /// `a` compared with `b`; unknown if either is NULL.
  pub fn compare(&mut self, cmp: Cmp, a: Value, b: Value) -> Cond {
    self.check_value(a);
    self.check_value(b);
    self.push_cond(CondNode::Compare(cmp, a, b))
  }

  /// True if `a`, a column of characters or of bytes, matches
  /// `pattern` as SQL's LIKE has it; unknown if the column is NULL. In
  /// the pattern `%` stands for any characters, none too, `_` for one,
  /// and `\` before either, or before itself, for that character. The
  /// pattern is in the column's character set and is not empty; the
  /// column's collation says which characters are the same.
  pub fn like(&mut self, a: Value, pattern: &[u8]) -> Cond {
    self.check_value(a);
    self.patterns.push(pattern.to_vec());
    let pattern = self.patterns.len() as u32 - 1;
    self.push_cond(CondNode::Like(a, pattern))
  }

  /// True if `a` does not match `pattern`: `not` of
  /// [`like`](Self::like), unknown if the column is NULL.
  pub fn not_like(&mut self, a: Value, pattern: &[u8]) -> Cond {
    let like = self.like(a, pattern);
    self.push_cond(CondNode::Not(like))
  }

  /// What `test` says of the bits of `a`, a BIT column, against
  /// `mask`, a [`constant`](Self::constant) of that column or of one of
  /// its type: whether all, not all, none or any of the mask's bits are
  /// set in the column. Unknown if the column or the mask is NULL.
  pub fn bit_test(&mut self, test: BitTest, a: Value, mask: Value) -> Cond {
    self.check_value(a);
    self.check_value(mask);
    self.push_cond(CondNode::BitTest(test, a, mask))
  }

  /// True if `a` is NULL.
  pub fn is_null(&mut self, a: Value) -> Cond {
    self.check_value(a);
    self.push_cond(CondNode::IsNull(a))
  }

  /// True if `a` is not NULL.
  pub fn is_not_null(&mut self, a: Value) -> Cond {
    self.check_value(a);
    self.push_cond(CondNode::IsNotNull(a))
  }

  /// `x AND y`.
  pub fn and(&mut self, x: Cond, y: Cond) -> Cond {
    self.check_cond(x);
    self.check_cond(y);
    self.push_cond(CondNode::And(x, y))
  }

  /// `x OR y`.
  pub fn or(&mut self, x: Cond, y: Cond) -> Cond {
    self.check_cond(x);
    self.check_cond(y);
    self.push_cond(CondNode::Or(x, y))
  }

  /// `NOT x`.
  pub fn not(&mut self, x: Cond) -> Cond {
    self.check_cond(x);
    self.push_cond(CondNode::Not(x))
  }

  /// Column `column` = `value`, once the condition has passed. A
  /// column is assigned once.
  pub fn assign(&mut self, column: u32, value: Value) {
    self.push_assignment(column, value, None);
  }

  /// Column `column` = `value` when `condition` is true, once the
  /// program's condition has passed. A column may be assigned under
  /// several conditions, though not then by [`assign`](Self::assign)
  /// too: they are tried in the order given, so the last that is true
  /// stands.
  pub fn assign_if(&mut self, column: u32, value: Value, condition: Cond) {
    self.check_cond(condition);
    self.push_assignment(column, value, Some(condition));
  }

  /// A check: unless `condition` is true the program refuses the row
  /// with `code`, a code of the application's own, 6000 to 6999
  /// (`IC_ERROR_BAD_PROGRAM` for another). Checks are made in the order
  /// given, before the program's condition and its assignments, and the
  /// first the row misses decides the code; a condition that is unknown,
  /// from a NULL, is missed. The operation fails with the code whatever
  /// its abort option. A program with checks is for key operations: a
  /// scan refuses it (`IC_ERROR_NOT_SUPPORTED`).
  pub fn refuse_unless(&mut self, condition: Cond, code: u32) {
    self.push_check(condition, code, false);
  }

  /// A check as [`refuse_unless`](Self::refuse_unless) makes one, the
  /// other way round: if `condition` is true the program refuses the
  /// row with `code`. The two differ for a condition that is unknown,
  /// from a NULL: such a row passes this check, where
  /// `refuse_unless` of the condition's NOT, unknown too, refuses it.
  pub fn refuse_if(&mut self, condition: Cond, code: u32) {
    self.push_check(condition, code, true);
  }

  fn push_check(&mut self, condition: Cond, code: u32, when: bool) {
    self.check_cond(condition);
    if code < u32::from(interp::IC_REFUSE_OWN_FIRST)
      || code > u32::from(interp::IC_REFUSE_OWN_LAST)
    {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.checks.push(Check {
      condition,
      code: code as u16,
      when,
    });
  }

  /// True if the program runs on a row its operation inserts: only
  /// for a write that asks for its program there
  /// (`WriteKeyArgs::program_on_insert`), and never unknown. Such a row
  /// has its columns' defaults, NULL where there is none, and the
  /// write's values only after the program. Anywhere else it is false.
  pub fn inserts(&mut self) -> Cond {
    let op_type = self.push_value(ValueNode::OpType);
    let insert = self.integer(IC_OP_TYPE_INSERT);
    self.compare(Cmp::Eq, op_type, insert)
  }

  /// Output `output`, 0 to 15, = `value`, once the program's condition
  /// has passed and before its assignments, so that a column read for
  /// it is as the row had it. The operation reads it back: a key
  /// operation's query has it (`ApidQuery::output`), and a scan has it
  /// for each row. The value must not be NULL: a NULL fails the
  /// program (878). An output is given once, and its number is one
  /// (`IC_ERROR_BAD_PROGRAM` otherwise).
  pub fn output(&mut self, output: u32, value: Value) {
    self.check_value(value);
    let mut given = false;
    for (other, _) in &self.outputs {
      if *other == output {
        given = true;
      }
    }
    if output >= IC_PROGRAM_OUTPUTS || given {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.outputs.push((output, value));
  }

  /// A scan stops in a fragment after the first row there that passes
  /// the program's condition and has `condition` true: the row is
  /// returned and is its fragment's last. The scan's other fragments go
  /// on, each to a last row of its own, so a scan of a table of several
  /// partitions may return a row from each. A condition that is unknown,
  /// from a NULL, does not stop it. A key operation runs the program as
  /// if this were not said: the condition is not worked out there, so
  /// it cannot fail one. A program has one such condition
  /// (`IC_ERROR_BAD_PROGRAM` for a second). A continuous scan does not
  /// take the program (`IC_ERROR_NOT_SUPPORTED`): RonDB 26.10 aborts the
  /// data node on it.
  pub fn stop_after(&mut self, condition: Cond) {
    self.check_cond(condition);
    if self.stop.is_some() {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.stop = Some(condition);
  }

  /// Compile the checks, the condition under `top`, none for a program
  /// without one, and the assignments. The first error met in building
  /// comes back here.
  pub fn finish(&self, top: Option<Cond>) -> Result<Arc<Program>, IcError> {
    if let Some(e) = self.error {
      return Err(e);
    }
    let c = self.compile(top, true)?;
    // A key operation's code is without the condition to stop, which
    // it would otherwise work out for nothing, and might fail on.
    let mut key_code = None;
    if self.stop.is_some() {
      let key = self.compile(top, false)?;
      key_code = Some((key.w.words().to_vec(), key.refusals));
    }
    let mut outputs: u32 = 0;
    for (output, _) in &self.outputs {
      outputs |= 1 << output;
    }
    Ok(Arc::new(Program {
      table: Arc::clone(&self.table),
      code: c.w.words().to_vec(),
      refusals: c.refusals,
      key_code,
      updates: c.updates,
      inputs: c.inputs,
      writes: !self.assignments.is_empty(),
      own_codes: !self.checks.is_empty(),
      stops: self.stop.is_some(),
      outputs,
      uses_disk: self.uses_disk(),
    }))
  }

  /// The program's instructions, with its condition to stop a scan's
  /// fragment if `stops`.
  fn compile(
    &self,
    top: Option<Cond>,
    stops: bool,
  ) -> Result<Compiler<'_>, IcError> {
    let mut c = Compiler {
      b: self,
      w: ProgramWriter::new(),
      refusals: Vec::new(),
      updates: Vec::new(),
      inputs: 0,
      terms: 0,
      stops,
    };
    // Each check jumps to its own refusal, placed after the rest.
    let mut missed: Vec<Label> = Vec::with_capacity(self.checks.len());
    for check in &self.checks {
      let tree = c.normalize(check.condition, false, 0)?;
      let to = c.w.new_label();
      c.cond(&tree, to, check.when)?;
      missed.push(to);
    }
    match top {
      Some(top) => {
        if top.0 as usize >= self.conds.len() {
          return Err(IcError::new(err::IC_ERROR_BAD_PROGRAM));
        }
        let tree = c.normalize(top, false, 0)?;
        if let Norm::Any(_) = tree {
          // An OR jumps to the acceptance; falling through refuses.
          let accept = c.w.new_label();
          c.cond(&tree, accept, true)?;
          c.refuse();
          c.w.place(accept);
          c.assignments()?;
          c.accept()?;
        } else {
          let refuse = c.w.new_label();
          c.cond(&tree, refuse, false)?;
          c.assignments()?;
          c.accept()?;
          c.w.place(refuse);
          c.refuse();
        }
      }
      None => {
        c.assignments()?;
        c.accept()?;
      }
    }
    for (check, to) in self.checks.iter().zip(missed) {
      c.w.place(to);
      c.w.refuse(check.code);
    }
    // The length first: a program too long may also have a jump too
    // far, and is to be called too long.
    if c.w.len() > IC_MAX_PROGRAM_WORDS {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    c.w.finish()?;
    Ok(c)
  }

  /// True if a column the builder reads or assigns is kept on disk.
  /// Every column made with it counts, used by this program's tree or
  /// not: allowing the disk where it is not needed costs only the
  /// shortcut a memory-only read takes.
  fn uses_disk(&self) -> bool {
    let on_disk = |id: u32| match self.table.field(id) {
      Some(column) => column.storage_kind == table_props::IC_STORAGE_DISK,
      None => false,
    };
    for value in &self.values {
      if let ValueNode::Column(id) = value {
        if on_disk(*id) {
          return true;
        }
      }
    }
    for assignment in &self.assignments {
      if on_disk(assignment.column) {
        return true;
      }
    }
    false
  }

  fn constant_bytes(
    &self,
    rec: &Record,
    row: &[u8],
    id: u32,
  ) -> Result<Option<Vec<u8>>, IcError> {
    constant_of(&self.table, rec, row, id)
  }

  fn push_assignment(
    &mut self,
    column: u32,
    value: Value,
    condition: Option<Cond>,
  ) {
    if self.table.field(column).is_none() {
      self.fail(err::IC_ERROR_NO_SUCH_FIELD);
    }
    self.check_value(value);
    self.assignments.push(Assignment {
      column,
      value,
      condition,
    });
  }

  /// A value or condition refers only to those made before it, so the
  /// tree has no loops.
  fn check_value(&mut self, v: Value) {
    if v.0 as usize >= self.values.len() {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
    }
  }

  fn check_cond(&mut self, c: Cond) {
    if c.0 as usize >= self.conds.len() {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
    }
  }

  fn push_value(&mut self, node: ValueNode) -> Value {
    self.values.push(node);
    Value(self.values.len() as u32 - 1)
  }

  fn push_cond(&mut self, node: CondNode) -> Cond {
    self.conds.push(node);
    Cond(self.conds.len() as u32 - 1)
  }

  /// Keep the first error.
  fn fail(&mut self, code: i32) {
    if self.error.is_none() {
      self.error = Some(IcError::new(code));
    }
  }
}

/// A compiled program, for one table: made once and shared, run by any
/// number of operations, each with its own inputs.
#[derive(Debug)]
pub struct Program {
  table: Arc<TableDef>,
  /// The instructions, the condition refusing with 626 and each check
  /// with its own code.
  code: Vec<u32>,
  /// Where the condition's `REFUSE` words are, for another code; the
  /// checks' are not among them.
  refusals: Vec<u32>,
  /// The instructions a key operation runs, and their `REFUSE` words,
  /// where they are not the scan's: a program with a condition to stop
  /// a fragment, which a key operation leaves out.
  key_code: Option<(Vec<u32>, Vec<u32>)>,
  /// The updates after the program, as a write sends them.
  updates: Vec<u32>,
  /// The inputs it reads, a bit each.
  inputs: u32,
  writes: bool,
  /// It has checks, which refuse with codes of the application's own.
  own_codes: bool,
  /// It ends a fragment at a row.
  stops: bool,
  /// The outputs it writes, a bit each.
  outputs: u32,
  /// It reads or assigns a column kept on disk.
  uses_disk: bool,
}

/// What an [`InstructionBuilder`](crate::instructions::InstructionBuilder)
/// hands over of the program it wrote.
pub(crate) struct ProgramParts {
  pub(crate) table: Arc<TableDef>,
  pub(crate) code: Vec<u32>,
  pub(crate) refusals: Vec<u32>,
  pub(crate) inputs: u32,
  pub(crate) writes: bool,
  pub(crate) own_codes: bool,
  pub(crate) stops: bool,
  pub(crate) outputs: u32,
  pub(crate) uses_disk: bool,
}

impl Program {
  /// A program written an instruction at a time, with no updates after
  /// it.
  pub(crate) fn from_parts(parts: ProgramParts) -> Program {
    Program {
      table: parts.table,
      code: parts.code,
      refusals: parts.refusals,
      key_code: None,
      updates: Vec::new(),
      inputs: parts.inputs,
      writes: parts.writes,
      own_codes: parts.own_codes,
      stops: parts.stops,
      outputs: parts.outputs,
      uses_disk: parts.uses_disk,
    }
  }

  /// The table it is for.
  pub fn table(&self) -> &Arc<TableDef> {
    &self.table
  }

  /// Its instructions, refusing with 626.
  pub fn words(&self) -> &[u32] {
    &self.code
  }

  /// The updates after it: column headers and values, as a write sends
  /// them.
  pub fn updates(&self) -> &[u32] {
    &self.updates
  }

  /// True if it assigns columns, which only an update may.
  pub fn writes(&self) -> bool {
    self.writes
  }

  /// True if it has checks, which refuse with codes of the
  /// application's own: a key operation may run it, a scan may not.
  pub fn own_codes(&self) -> bool {
    self.own_codes
  }

  /// True if it ends a fragment at a row: a scan stops there, but a
  /// continuous scan does not take it.
  pub fn stops(&self) -> bool {
    self.stops
  }

  /// True if it reads or assigns a column kept on disk: an operation
  /// running it reads the disk, whatever else it reads (chapter 05
  /// §7.2, flag 9).
  pub fn uses_disk(&self) -> bool {
    self.uses_disk
  }

  /// The outputs it writes, a bit each, output 0 the lowest: an
  /// operation reads these back once the program has passed its row.
  /// Each must be written on every way through the program that
  /// accepts: one left unwritten fails the operation (946).
  pub fn outputs(&self) -> u32 {
    self.outputs
  }

  /// The reads of its outputs, appended to `out`.
  pub(crate) fn output_reads_into(&self, out: &mut Vec<u32>) {
    interp::output_reads_into(self.outputs, out);
  }

  /// The inputs it reads, a bit each: an operation sends these.
  pub fn inputs(&self) -> u32 {
    self.inputs
  }

  /// Its instructions, appended to `out`, its condition refusing with
  /// `refusal`; a check refuses with its own code whatever that is.
  pub fn code_into(&self, refusal: u16, out: &mut Vec<u32>) {
    Program::patched_into(&self.code, &self.refusals, refusal, out);
  }

  /// As [`code_into`](Self::code_into), for a key operation: without
  /// the condition to stop a scan's fragment, if the program has one.
  pub fn key_code_into(&self, refusal: u16, out: &mut Vec<u32>) {
    match &self.key_code {
      Some((code, refusals)) => {
        Program::patched_into(code, refusals, refusal, out);
      }
      None => self.code_into(refusal, out),
    }
  }

  fn patched_into(
    code: &[u32],
    refusals: &[u32],
    refusal: u16,
    out: &mut Vec<u32>,
  ) {
    let start = out.len();
    out.extend_from_slice(code);
    if refusal == interp::IC_REFUSE_NO_ROW {
      return;
    }
    for &at in refusals {
      let word = &mut out[start + at as usize];
      *word = (*word & 0xFFFF) | ((refusal as u32) << 16);
    }
  }

  /// The inputs it reads, taken from `values`, appended to `out` as
  /// they go in front of the reads before it.
  pub fn inputs_into(
    &self,
    values: &[i64; IC_PROGRAM_INPUTS as usize],
    out: &mut Vec<u32>,
  ) {
    interp::inputs_into(self.inputs, values, out);
  }
}

/// An interpreted operation's column section, written a part at a time
/// into a buffer: the five sizes first, each filled in as its part
/// ends. The parts are the reads before the program, with the inputs in
/// front; the program; the updates after it; the reads after those; and
/// the subroutines, which ours have none of. Verify: chapter 05 §9.5.
pub(crate) struct Section<'b> {
  out: &'b mut Vec<u32>,
  part: usize,
  start: usize,
}

impl<'b> Section<'b> {
  /// A section in `out`, cleared first.
  pub(crate) fn new(out: &'b mut Vec<u32>) -> Section<'b> {
    out.clear();
    out.extend_from_slice(&[0; 5]);
    Section {
      out,
      part: 0,
      start: 5,
    }
  }

  /// The buffer, for the part being written.
  pub(crate) fn out(&mut self) -> &mut Vec<u32> {
    self.out
  }

  /// End the part being written; the next begins.
  pub(crate) fn end_part(&mut self) {
    if self.part < 5 {
      self.out[self.part] = (self.out.len() - self.start) as u32;
      self.part += 1;
      self.start = self.out.len();
    }
  }
}

pub(crate) use interp::split_outputs;

/// A scan's column section with `program` as its filter, into `out`,
/// cleared first: the inputs it reads from `inputs` and `read`, what a
/// key read of the same record sends; the program, refusing with 626,
/// which skips the row; and nothing after. Verify: chapter 05 §7.2,
/// §9.5.
pub(crate) fn scan_section_into(
  program: &Program,
  inputs: &[i64; IC_PROGRAM_INPUTS as usize],
  read: &[u32],
  out: &mut Vec<u32>,
) {
  let mut section = Section::new(out);
  program.inputs_into(inputs, section.out());
  // A scan reads once its program has run: the outputs come first in
  // each row.
  program.output_reads_into(section.out());
  section.out().extend_from_slice(read);
  section.end_part();
  program.code_into(interp::IC_REFUSE_NO_ROW, section.out());
  section.end_part();
  section.end_part();
  section.end_part();
  section.end_part();
}

/// Refuse a program over another table than `table`, one that assigns
/// columns where only a read or a delete runs it, or one with checks
/// where a scan runs it: a code of the application's own would end the
/// scan (chapter 05 §9.4).
pub(crate) fn check_program(
  program: &Program,
  table: &TableDef,
  may_write: bool,
  is_scan: bool,
) -> Result<(), IcError> {
  let ours = program.table();
  if ours.table_id() != table.table_id()
    || ours.table_version() != table.table_version()
  {
    return Err(IcError::new(err::IC_ERROR_BAD_PROGRAM));
  }
  if program.writes() && !may_write {
    return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED));
  }
  if program.own_codes() && is_scan {
    return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED));
  }
  Ok(())
}

/// A condition with its NOTs taken down to the terms: a term, perhaps
/// negated, or an AND or OR of several.
enum Norm {
  Term(Cond, bool),
  All(Vec<Norm>),
  Any(Vec<Norm>),
}

struct Compiler<'a> {
  b: &'a ProgramBuilder,
  w: ProgramWriter,
  refusals: Vec<u32>,
  updates: Vec<u32>,
  inputs: u32,
  terms: usize,
  /// The builder's condition to stop a fragment is compiled.
  stops: bool,
}

impl<'a> Compiler<'a> {
  /// `c`, negated if `negated`, with its NOTs taken down to the terms
  /// and its ANDs and ORs flattened. An AND within an AND joins it, so
  /// does an OR within an OR; only where the two alternate is there a
  /// level more.
  fn normalize(
    &mut self,
    c: Cond,
    negated: bool,
    depth: u32,
  ) -> Result<Norm, IcError> {
    if depth > IC_MAX_DEPTH {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    let b = self.b;
    let (c, negated) = self.strip_not(c, negated);
    let all = match b.conds[c.0 as usize] {
      CondNode::And(_, _) => !negated,
      CondNode::Or(_, _) => negated,
      _ => {
        self.count_term()?;
        return Ok(Norm::Term(c, negated));
      }
    };
    let mut items: Vec<Norm> = Vec::new();
    let mut stack: Vec<(Cond, bool)> = vec![(c, negated)];
    while let Some((c, negated)) = stack.pop() {
      let (c, negated) = self.strip_not(c, negated);
      let (x, y, this_all) = match b.conds[c.0 as usize] {
        CondNode::And(x, y) => (x, y, !negated),
        CondNode::Or(x, y) => (x, y, negated),
        _ => {
          self.count_term()?;
          items.push(Norm::Term(c, negated));
          continue;
        }
      };
      if this_all == all {
        // x comes off first, keeping the order written.
        stack.push((y, negated));
        stack.push((x, negated));
      } else {
        items.push(self.normalize(c, negated, depth + 1)?);
      }
    }
    if all {
      Ok(Norm::All(items))
    } else {
      Ok(Norm::Any(items))
    }
  }

  fn strip_not(&self, mut c: Cond, mut negated: bool) -> (Cond, bool) {
    while let CondNode::Not(x) = self.b.conds[c.0 as usize] {
      c = x;
      negated = !negated;
    }
    (c, negated)
  }

  fn count_term(&mut self) -> Result<(), IcError> {
    self.terms += 1;
    if self.terms > IC_MAX_TERMS {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    Ok(())
  }

  /// Jump to `to` when `tree` is true (`when`), or when it is not;
  /// otherwise go on.
  fn cond(
    &mut self,
    tree: &Norm,
    to: Label,
    when: bool,
  ) -> Result<(), IcError> {
    match tree {
      Norm::Term(c, negated) => self.term(*c, *negated, to, when)?,
      Norm::All(items) => {
        if when {
          self.through(items, to, false)?;
        } else {
          for item in items {
            self.cond(item, to, false)?;
          }
        }
      }
      Norm::Any(items) => {
        if when {
          for item in items {
            self.cond(item, to, true)?;
          }
        } else {
          self.through(items, to, true)?;
        }
      }
    }
    if self.w.len() > IC_MAX_PROGRAM_WORDS {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    Ok(())
  }

  /// Jump to `to` when an AND of `items` is true (`skip_on` false), or
  /// when an OR of them is not (`skip_on` true): each item but the last
  /// skips past when it settles the whole the other way, and the last
  /// decides.
  fn through(
    &mut self,
    items: &[Norm],
    to: Label,
    skip_on: bool,
  ) -> Result<(), IcError> {
    let (last, rest) = match items.split_last() {
      Some(split) => split,
      None => return Ok(()),
    };
    let skip = self.w.new_label();
    for item in rest {
      self.cond(item, skip, skip_on)?;
    }
    self.cond(last, to, !skip_on)?;
    self.w.place(skip);
    Ok(())
  }

  fn term(
    &mut self,
    c: Cond,
    negated: bool,
    to: Label,
    when: bool,
  ) -> Result<(), IcError> {
    let b = self.b;
    match b.conds[c.0 as usize] {
      CondNode::Compare(cmp, a, b) => {
        let cmp = if negated { cmp.negated() } else { cmp };
        self.compare(cmp, a, b, to, when)
      }
      CondNode::IsNull(v) => self.null_test(v, !negated, to, when),
      CondNode::IsNotNull(v) => self.null_test(v, negated, to, when),
      CondNode::Like(v, pattern) => self.like(v, pattern, negated, to, when),
      CondNode::BitTest(test, v, mask) => {
        let test = if negated { test.negated() } else { test };
        self.bit_test(test, v, mask, to, when)
      }
      _ => Err(IcError::new(err::IC_ERROR_INCONSISTENT_DATA)),
    }
  }

  /// A term whose truth is known before the row is: jump if it is
  /// what `when` asks.
  fn fixed(&mut self, is_true: bool, to: Label, when: bool) {
    if is_true == when {
      self.w.jump(to);
    }
  }

  fn compare(
    &mut self,
    cmp: Cmp,
    a: Value,
    b: Value,
    to: Label,
    when: bool,
  ) -> Result<(), IcError> {
    let builder = self.b;
    if self.is_null_constant(a) || self.is_null_constant(b) {
      // Unknown, as SQL has a comparison with NULL, either way round;
      // a side that can fail is still worked out.
      for side in [a, b] {
        if self.may_fail(side, 0)? {
          self.eval(side, 0, 0)?;
        }
      }
      self.fixed(false, to, when);
      return Ok(());
    }
    let left = &builder.values[a.0 as usize];
    let right = &builder.values[b.0 as usize];
    match (left, right) {
      (
        ValueNode::Column(column),
        ValueNode::Constant {
          column: of,
          bytes: Some(bytes),
        },
      ) => {
        self.same_type(*column, *of)?;
        // The value stands first in a column test.
        self.column_test(cmp.swapped(), *column, bytes, to, when);
        Ok(())
      }
      (
        ValueNode::Constant {
          column: of,
          bytes: Some(bytes),
        },
        ValueNode::Column(column),
      ) => {
        self.same_type(*column, *of)?;
        self.column_test(cmp, *column, bytes, to, when);
        Ok(())
      }
      (ValueNode::Column(column), ValueNode::Column(other)) => {
        self.same_type(*column, *other)?;
        // The other column stands first, as the value does.
        self.column_pair(cmp.swapped(), *column, *other, to, when);
        Ok(())
      }
      _ => self.register_compare(cmp, a, b, to, when),
    }
  }

  /// A LIKE, or with `negated` a NOT LIKE: one column test, the
  /// pattern as it stands for its value. A NULL column is unknown, so
  /// it does not jump where the term is to be true and does where it
  /// is not.
  fn like(
    &mut self,
    v: Value,
    pattern: u32,
    negated: bool,
    to: Label,
    when: bool,
  ) -> Result<(), IcError> {
    let b = self.b;
    let column = match b.values[v.0 as usize] {
      ValueNode::Column(column) => column,
      _ => return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED)),
    };
    if !is_matched(self.attr(column)?) {
      return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED));
    }
    let pattern = &b.patterns[pattern as usize];
    // A value of no bytes is a NULL to the data node.
    if pattern.is_empty() {
      return Err(IcError::new(err::IC_ERROR_BAD_PROGRAM));
    }
    let (cmp, rule) = if when {
      (negated, NullRule::GoOn)
    } else {
      (!negated, NullRule::Jump)
    };
    let cmp = if cmp {
      ColumnCmp::NotLike
    } else {
      ColumnCmp::Like
    };
    self.w.test_column_value(cmp, rule, column, pattern, to);
    Ok(())
  }

  /// A test of a BIT column's bits: one column test, the mask for its
  /// value. A NULL column is unknown, as it is to a LIKE; so is a NULL
  /// mask, which the row is not asked about.
  fn bit_test(
    &mut self,
    test: BitTest,
    v: Value,
    mask: Value,
    to: Label,
    when: bool,
  ) -> Result<(), IcError> {
    let b = self.b;
    let column = match b.values[v.0 as usize] {
      ValueNode::Column(column) => column,
      _ => return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED)),
    };
    let attr = self.attr(column)?;
    if !is_bits(attr) {
      return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED));
    }
    let (of, bytes) = match &b.values[mask.0 as usize] {
      ValueNode::Constant { column, bytes } => (*column, bytes),
      _ => return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED)),
    };
    self.same_type(column, of)?;
    let bytes = match bytes {
      Some(bytes) => mask_of(attr, bytes),
      None => {
        self.fixed(false, to, when);
        return Ok(());
      }
    };
    let (test, rule) = if when {
      (test, NullRule::GoOn)
    } else {
      (test.negated(), NullRule::Jump)
    };
    self
      .w
      .test_column_value(test.column_cmp(), rule, column, &bytes, to);
    Ok(())
  }

  /// A column test, `cmp` with the value first.
  fn column_test(
    &mut self,
    cmp: Cmp,
    column: u32,
    bytes: &[u8],
    to: Label,
    when: bool,
  ) {
    if when {
      let c = cmp.column_cmp();
      self
        .w
        .test_column_value(c, NullRule::GoOn, column, bytes, to);
    } else {
      let c = cmp.negated().column_cmp();
      self
        .w
        .test_column_value(c, NullRule::Jump, column, bytes, to);
    }
  }

  /// A test of two columns, `cmp` with `other` first.
  fn column_pair(
    &mut self,
    cmp: Cmp,
    column: u32,
    other: u32,
    to: Label,
    when: bool,
  ) {
    if when {
      let c = cmp.column_cmp();
      self
        .w
        .test_column_column(c, NullRule::GoOn, column, other, to);
    } else {
      let c = cmp.negated().column_cmp();
      self
        .w
        .test_column_column(c, NullRule::Jump, column, other, to);
    }
  }

  /// `a` in register 0, `b` in register 1, compared once neither is
  /// NULL.
  fn register_compare(
    &mut self,
    cmp: Cmp,
    a: Value,
    b: Value,
    to: Label,
    when: bool,
  ) -> Result<(), IcError> {
    let a_null = self.eval(a, 0, 0)?;
    let b_null = self.eval(b, 1, 0)?;
    if when {
      let skip = self.w.new_label();
      if a_null {
        self.w.jump_if_null(0, skip);
      }
      if b_null {
        self.w.jump_if_null(1, skip);
      }
      self.w.jump_if(cmp.reg_cmp(), 0, 1, to);
      self.w.place(skip);
    } else {
      if a_null {
        self.w.jump_if_null(0, to);
      }
      if b_null {
        self.w.jump_if_null(1, to);
      }
      self.w.jump_if(cmp.negated().reg_cmp(), 0, 1, to);
    }
    Ok(())
  }

  /// `v IS NULL` if `is_null`, else `v IS NOT NULL`.
  fn null_test(
    &mut self,
    v: Value,
    is_null: bool,
    to: Label,
    when: bool,
  ) -> Result<(), IcError> {
    // Jump on a NULL when the term is then what `when` asks.
    let on_null = is_null == when;
    let b = self.b;
    if let ValueNode::Column(column) = b.values[v.0 as usize] {
      if self.attr(column)?.nullable {
        if on_null {
          self.w.jump_if_column_null(column, to);
        } else {
          self.w.jump_if_column_value(column, to);
        }
        return Ok(());
      }
    }
    if self.is_null_constant(v) {
      self.fixed(is_null, to, when);
      return Ok(());
    }
    if !self.may_be_null(v, 0)? {
      // Never NULL, so the answer is known; but a value that can fail
      // is still worked out, so that it fails as it would anywhere.
      if self.may_fail(v, 0)? {
        self.eval(v, 0, 0)?;
      }
      self.fixed(!is_null, to, when);
      return Ok(());
    }
    self.eval(v, 0, 0)?;
    if on_null {
      self.w.jump_if_null(0, to);
    } else {
      self.w.jump_if_value(0, to);
    }
    Ok(())
  }

  /// True if working `v` out can fail the program, or the finish: a
  /// sum or a product, which may not fit 64 bits, a division, whose
  /// divisor may be 0, and a shift, whose count may be no count of
  /// bits.
  fn may_fail(&self, v: Value, depth: u32) -> Result<bool, IcError> {
    if depth > IC_MAX_DEPTH {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    match &self.b.values[v.0 as usize] {
      ValueNode::Column(_)
      | ValueNode::Constant { .. }
      | ValueNode::Integer(_)
      | ValueNode::Input(_)
      | ValueNode::OpType => Ok(false),
      ValueNode::Add(..) | ValueNode::Subtract(..) | ValueNode::Math(..) => {
        Ok(true)
      }
      ValueNode::Bits(op, x, y) => Ok(
        op.is_shift()
          || self.may_fail(*x, depth + 1)?
          || self.may_fail(*y, depth + 1)?,
      ),
      ValueNode::BitNot(x) => self.may_fail(*x, depth + 1),
    }
  }

  fn is_null_constant(&self, v: Value) -> bool {
    matches!(
      self.b.values[v.0 as usize],
      ValueNode::Constant { bytes: None, .. }
    )
  }

  fn may_be_null(&self, v: Value, depth: u32) -> Result<bool, IcError> {
    if depth > IC_MAX_DEPTH {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    match &self.b.values[v.0 as usize] {
      ValueNode::Column(column) => Ok(self.attr(*column)?.nullable),
      ValueNode::Constant { bytes, .. } => Ok(bytes.is_none()),
      ValueNode::Integer(_) | ValueNode::Input(_) | ValueNode::OpType => {
        Ok(false)
      }
      ValueNode::Add(x, y)
      | ValueNode::Subtract(x, y)
      | ValueNode::Math(_, x, y)
      | ValueNode::Bits(_, x, y) => Ok(
        self.may_be_null(*x, depth + 1)? || self.may_be_null(*y, depth + 1)?,
      ),
      ValueNode::BitNot(x) => self.may_be_null(*x, depth + 1),
    }
  }

  /// Work `v` out into register `reg`, using those above it as it needs;
  /// true if it may come out NULL.
  fn eval(&mut self, v: Value, reg: u32, depth: u32) -> Result<bool, IcError> {
    if reg >= interp::IC_INTERP_REGISTERS || depth > IC_MAX_DEPTH {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    let b = self.b;
    match &b.values[v.0 as usize] {
      ValueNode::Column(column) => {
        let attr = self.attr(*column)?;
        if !is_integer(attr) {
          return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED));
        }
        self.w.read_column(reg, *column);
        Ok(attr.nullable)
      }
      ValueNode::Constant { column, bytes } => match bytes {
        Some(bytes) => {
          let value = integer_of(self.attr(*column)?, bytes)?;
          self.set_integer(reg, value);
          Ok(false)
        }
        None => {
          self.w.set_null(reg);
          Ok(true)
        }
      },
      ValueNode::Integer(value) => {
        self.set_integer(reg, *value);
        Ok(false)
      }
      ValueNode::Input(input) => {
        self.w.read_input(reg, *input);
        self.inputs |= 1 << *input;
        Ok(false)
      }
      ValueNode::OpType => {
        self.w.load_op_type(reg);
        Ok(false)
      }
      ValueNode::Add(x, y) => self.arith(true, *x, *y, reg, depth),
      ValueNode::Subtract(x, y) => self.arith(false, *x, *y, reg, depth),
      ValueNode::Math(op, x, y) => self.math(*op, *x, *y, reg, depth),
      ValueNode::Bits(op, x, y) => self.bits(*op, *x, *y, reg, depth),
      ValueNode::BitNot(x) => {
        let null = self.eval(*x, reg, depth + 1)?;
        self.w.bit_not(reg, reg);
        Ok(null)
      }
    }
  }

  /// `x op y` into `reg`; an integer that fits the field stands in the
  /// instruction itself, on either side of a product.
  fn math(
    &mut self,
    op: MathOp,
    x: Value,
    y: Value,
    reg: u32,
    depth: u32,
  ) -> Result<bool, IcError> {
    if let ValueNode::Integer(k) = self.b.values[y.0 as usize] {
      // A division by an integer that is 0 never works.
      if op.divides() && k == 0 {
        return Err(IcError::new(err::IC_ERROR_BAD_PROGRAM));
      }
      if (0..=0xFFFF).contains(&k) {
        let null = self.eval(x, reg, depth + 1)?;
        self.w.math_imm(op, reg, reg, k as u16);
        return Ok(null);
      }
    }
    if op == MathOp::Multiply {
      if let ValueNode::Integer(k) = self.b.values[x.0 as usize] {
        if (0..=0xFFFF).contains(&k) {
          let null = self.eval(y, reg, depth + 1)?;
          self.w.math_imm(op, reg, reg, k as u16);
          return Ok(null);
        }
      }
    }
    let x_null = self.eval(x, reg, depth + 1)?;
    let y_null = self.eval(y, reg + 1, depth + 1)?;
    self.w.math(op, reg, reg, reg + 1);
    Ok(x_null || y_null)
  }

  /// `x op y` into `reg`; an integer that fits the field stands in the
  /// instruction itself.
  fn bits(
    &mut self,
    op: BitOp,
    x: Value,
    y: Value,
    reg: u32,
    depth: u32,
  ) -> Result<bool, IcError> {
    if let ValueNode::Integer(k) = self.b.values[y.0 as usize] {
      // A shift by an integer that is no count of bits never works.
      if op.is_shift() && !(0..=i64::from(interp::IC_MAX_SHIFT)).contains(&k) {
        return Err(IcError::new(err::IC_ERROR_BAD_PROGRAM));
      }
      if (0..=0xFFFF).contains(&k) {
        let null = self.eval(x, reg, depth + 1)?;
        self.w.bits_imm(op, reg, reg, k as u16);
        return Ok(null);
      }
    }
    let x_null = self.eval(x, reg, depth + 1)?;
    let y_null = self.eval(y, reg + 1, depth + 1)?;
    self.w.bits(op, reg, reg, reg + 1);
    Ok(x_null || y_null)
  }

  /// `x + y` or `x − y` into `reg`; an integer that fits the field is
  /// added or subtracted as it stands.
  fn arith(
    &mut self,
    add: bool,
    x: Value,
    y: Value,
    reg: u32,
    depth: u32,
  ) -> Result<bool, IcError> {
    if let Some(k) = self.immediate(y) {
      let null = self.eval(x, reg, depth + 1)?;
      self.add_immediate(add == (k >= 0), k.unsigned_abs() as u16, reg);
      return Ok(null);
    }
    if add {
      if let Some(k) = self.immediate(x) {
        let null = self.eval(y, reg, depth + 1)?;
        self.add_immediate(k >= 0, k.unsigned_abs() as u16, reg);
        return Ok(null);
      }
    }
    let x_null = self.eval(x, reg, depth + 1)?;
    let y_null = self.eval(y, reg + 1, depth + 1)?;
    if add {
      self.w.add(reg, reg, reg + 1);
    } else {
      self.w.subtract(reg, reg, reg + 1);
    }
    Ok(x_null || y_null)
  }

  /// An integer of at most 16 bits, either sign.
  fn immediate(&self, v: Value) -> Option<i64> {
    match self.b.values[v.0 as usize] {
      ValueNode::Integer(k) if k.unsigned_abs() <= 0xFFFF => Some(k),
      _ => None,
    }
  }

  fn add_immediate(&mut self, plus: bool, k: u16, reg: u32) {
    if plus {
      self.w.add_imm(reg, reg, k);
    } else {
      self.w.subtract_imm(reg, reg, k);
    }
  }

  /// `value` into `reg`, in the fewest words.
  fn set_integer(&mut self, reg: u32, value: i64) {
    if (0..=0xFFFF).contains(&value) {
      self.w.set_16(reg, value as u16);
    } else if (0..=u32::MAX as i64).contains(&value) {
      self.w.set_32(reg, value as u32);
    } else {
      self.w.set_64(reg, value as u64);
    }
  }

  fn assignments(&mut self) -> Result<(), IcError> {
    let b = self.b;
    // The outputs first, from the row as it was.
    for (output, value) in &b.outputs {
      self.eval(*value, 0, 0)?;
      self.w.write_output(*output, 0);
    }
    // A column is assigned once, or under conditions only.
    let mut assigned: Vec<(u32, bool)> = Vec::new();
    for a in &b.assignments {
      let always = a.condition.is_none();
      for (column, was_always) in &assigned {
        if *column == a.column && (always || *was_always) {
          return Err(IcError::new(err::IC_ERROR_FIELD_ALREADY_DEFINED));
        }
      }
      assigned.push((a.column, always));
      let target = self.attr(a.column)?;
      let value = &b.values[a.value.0 as usize];
      if let (ValueNode::Constant { column, bytes }, None) =
        (value, a.condition)
      {
        // Written after the program, as a write sends it.
        self.same_type(a.column, *column)?;
        match bytes {
          Some(bytes) => {
            let len = bytes.len() as u32;
            self
              .updates
              .push(column_header::column_header(a.column, len));
            row_codec::push_padded(&mut self.updates, bytes);
          }
          None => {
            self.updates.push(column_header::column_header(a.column, 0));
          }
        }
        continue;
      }
      if !is_wide_integer(target) {
        return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED));
      }
      let skip = self.w.new_label();
      if let Some(condition) = a.condition {
        let tree = self.normalize(condition, false, 0)?;
        self.cond(&tree, skip, false)?;
      }
      self.eval(a.value, 0, 0)?;
      self.w.write_column(a.column, 0);
      self.w.place(skip);
    }
    Ok(())
  }

  /// The row passes: as its fragment's last where the builder's
  /// condition to stop is true, else as any other.
  fn accept(&mut self) -> Result<(), IcError> {
    let stop = if self.stops { self.b.stop } else { None };
    if let Some(stop) = stop {
      let tree = self.normalize(stop, false, 0)?;
      let go_on = self.w.new_label();
      self.cond(&tree, go_on, false)?;
      self.w.accept_last();
      self.w.place(go_on);
    }
    self.w.accept();
    Ok(())
  }

  /// A `REFUSE`, its place kept for another code.
  fn refuse(&mut self) {
    self.refusals.push(self.w.len() as u32);
    self.w.refuse(interp::IC_REFUSE_NO_ROW);
  }

  fn attr(&self, column: u32) -> Result<&'a ColumnProps, IcError> {
    let b: &'a ProgramBuilder = self.b;
    match b.table.field(column) {
      Some(attr) => Ok(attr),
      None => Err(IcError::new(err::IC_ERROR_NO_SUCH_FIELD)),
    }
  }

  /// Columns compared, or a column and a constant, must be of one
  /// type, length, precision, scale and collation: the data node reads
  /// the one as though it were the other (chapter 05 §9.3).
  fn same_type(&self, x: u32, y: u32) -> Result<(), IcError> {
    if !is_same_type(self.attr(x)?, self.attr(y)?) {
      return Err(IcError::new(err::IC_ERROR_NOT_COMPARABLE));
    }
    Ok(())
  }
}

/// The value of column `id` in `row`, a row laid out by `rec`, a
/// record over `table`: its bytes as a column test takes them, `None`
/// for a NULL.
pub(crate) fn constant_of(
  table: &TableDef,
  rec: &Record,
  row: &[u8],
  id: u32,
) -> Result<Option<Vec<u8>>, IcError> {
  let of = rec.table();
  if of.table_id() != table.table_id()
    || of.table_version() != table.table_version()
  {
    return Err(IcError::new(err::IC_ERROR_RECORD_LAYOUT));
  }
  let position = match rec.position_of(id) {
    Some(position) => position,
    None => return Err(IcError::new(err::IC_ERROR_NO_SUCH_FIELD)),
  };
  match row_codec::field_value(rec, position, row)? {
    Some(bytes) => Ok(Some(bytes.to_vec())),
    None => Ok(None),
  }
}

/// Two columns one test compares are of one type, length, precision,
/// scale and collation.
pub(crate) fn is_same_type(a: &ColumnProps, b: &ColumnProps) -> bool {
  a.type_code == b.type_code
    && a.length == b.length
    && a.precision == b.precision
    && a.scale == b.scale
    && a.charset == b.charset
    && a.array_kind == b.array_kind
}

pub(crate) fn is_integer(attr: &ColumnProps) -> bool {
  (table_props::IC_TYPE_TINYINT..=table_props::IC_TYPE_BIGUNSIGNED)
    .contains(&attr.type_code)
}

/// The columns whose bits a mask tests: BIT.
pub(crate) fn is_bits(attr: &ColumnProps) -> bool {
  attr.type_code == table_props::IC_TYPE_BIT
}

/// A mask for a BIT column from `bytes`, a value of it: whole words,
/// the bits past the column's last put out, as the data node expects
/// of what it compares.
pub(crate) fn mask_of(attr: &ColumnProps, bytes: &[u8]) -> Vec<u8> {
  let mut mask = bytes.to_vec();
  let used = (attr.length % 32) as usize;
  let last = (attr.length / 32) as usize * 4;
  if used != 0 && mask.len() >= last + 4 {
    let mut word = [0u8; 4];
    word.copy_from_slice(&mask[last..last + 4]);
    let kept = u32::from_ne_bytes(word) & ((1u32 << used) - 1);
    mask[last..last + 4].copy_from_slice(&kept.to_ne_bytes());
    mask.truncate(last + 4);
  }
  mask
}

/// The columns a LIKE matches: characters and bytes, of a fixed size
/// or with one or two length bytes.
pub(crate) fn is_matched(attr: &ColumnProps) -> bool {
  matches!(
    attr.type_code,
    table_props::IC_TYPE_CHAR
      | table_props::IC_TYPE_VARCHAR
      | table_props::IC_TYPE_BINARY
      | table_props::IC_TYPE_VARBINARY
      | table_props::IC_TYPE_LONGVARCHAR
      | table_props::IC_TYPE_LONGVARBINARY
  )
}

/// The integer columns a register is written to: 32 and 64 bits.
pub(crate) fn is_wide_integer(attr: &ColumnProps) -> bool {
  matches!(
    attr.type_code,
    table_props::IC_TYPE_INT
      | table_props::IC_TYPE_UNSIGNED
      | table_props::IC_TYPE_BIGINT
      | table_props::IC_TYPE_BIGUNSIGNED
  )
}

/// The integer an integer column's bytes hold, little-endian as the
/// data node keeps them. An unsigned value above the largest signed one
/// has no place in a register's signed integer.
fn integer_of(attr: &ColumnProps, bytes: &[u8]) -> Result<i64, IcError> {
  let (size, signed) = match attr.type_code {
    table_props::IC_TYPE_TINYINT => (1, true),
    table_props::IC_TYPE_TINYUNSIGNED => (1, false),
    table_props::IC_TYPE_SMALLINT => (2, true),
    table_props::IC_TYPE_SMALLUNSIGNED => (2, false),
    table_props::IC_TYPE_MEDIUMINT => (3, true),
    table_props::IC_TYPE_MEDIUMUNSIGNED => (3, false),
    table_props::IC_TYPE_INT => (4, true),
    table_props::IC_TYPE_UNSIGNED => (4, false),
    table_props::IC_TYPE_BIGINT => (8, true),
    table_props::IC_TYPE_BIGUNSIGNED => (8, false),
    _ => return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED)),
  };
  if bytes.len() < size {
    return Err(IcError::new(err::IC_ERROR_INCONSISTENT_DATA));
  }
  let mut le = [0u8; 8];
  le[..size].copy_from_slice(&bytes[..size]);
  let raw = u64::from_le_bytes(le);
  if signed {
    let shift = 64 - 8 * size as u32;
    return Ok(((raw << shift) as i64) >> shift);
  }
  if raw > i64::MAX as u64 {
    return Err(IcError::new(err::IC_ERROR_NOT_SUPPORTED));
  }
  Ok(raw as i64)
}

/// The table the tests of programs run on, for the tests of the
/// operations that carry them.
#[cfg(test)]
pub(crate) fn test_table() -> Arc<TableDef> {
  tests::table()
}

/// The tests' table with column `disk` kept on disk.
#[cfg(test)]
pub(crate) fn test_table_with_disk(disk: u32) -> Arc<TableDef> {
  tests::table_with_disk(Some(disk))
}

/// As [`run_model`], saying the code a program refuses with, `None`
/// where it accepts; a program that runs more than 16 000 instructions
/// is an error, "886".
#[cfg(test)]
pub(crate) fn run_model_code(
  words: &[u32],
  row: &[Option<i64>],
  inputs: &[i64; 16],
) -> Result<(Option<u32>, tests::Writes), String> {
  tests::run_code(words, row, inputs)
}

/// Run a program's code on the tests' model of the interpreter over a
/// row of integer columns by id, for the tests of programs other
/// modules build: whether it accepts, and the columns it writes.
#[cfg(test)]
pub(crate) fn run_model(
  words: &[u32],
  row: &[Option<i64>],
  inputs: &[i64; 16],
) -> Result<(bool, tests::Writes), String> {
  tests::run(words, row, inputs)
}

#[cfg(test)]
mod tests {
  use super::*;
  use ic_signals::prop_stream::PropertyWriter;
  use ic_signals::table_props::parse_table_info;
  use ic_signals::table_props::IC_ARRAY_KIND_FIXED;
  use ic_signals::table_props::IC_ARRAY_KIND_SHORT_VARSIZE;
  use ic_signals::table_props::IC_TP_COLUMN_ARRAY_KIND;
  use ic_signals::table_props::IC_TP_COLUMN_COUNT;
  use ic_signals::table_props::IC_TP_COLUMN_END;
  use ic_signals::table_props::IC_TP_COLUMN_ID;
  use ic_signals::table_props::IC_TP_COLUMN_IN_KEY;
  use ic_signals::table_props::IC_TP_COLUMN_LENGTH;
  use ic_signals::table_props::IC_TP_COLUMN_NAME;
  use ic_signals::table_props::IC_TP_COLUMN_NULLABLE;
  use ic_signals::table_props::IC_TP_COLUMN_PRECISION;
  use ic_signals::table_props::IC_TP_COLUMN_STORAGE;
  use ic_signals::table_props::IC_TP_COLUMN_TYPE;
  use ic_signals::table_props::IC_TP_TABLE_NAME;
  use ic_signals::table_props::IC_TYPE_BIGUNSIGNED;
  use ic_signals::table_props::IC_TYPE_CHAR;
  use ic_signals::table_props::IC_TYPE_INT;
  use ic_signals::table_props::IC_TYPE_VARCHAR;

  // Columns as interp.pcap's interp_t has them (chapter 05 §9.6),
  // with two more: 0 id INT key, 1 val INT NULL, 2 name VARCHAR(32)
  // NULL, 3 code CHAR(4) NULL, 4 big BIGINT UNSIGNED NULL, 5 n INT,
  // 6 w INT NULL.
  const ID: u32 = 0;
  const VAL: u32 = 1;
  const NAME: u32 = 2;
  const CODE: u32 = 3;
  const BIG: u32 = 4;
  const N: u32 = 5;
  const W: u32 = 6;
  const FLAGS: u32 = 7;

  struct Column {
    name: &'static str,
    type_code: u32,
    length: u32,
    nullable: bool,
    // Sent for every variable-sized column: what makes a value carry
    // its length.
    array_kind: u32,
    charset: u32,
  }

  const fn column(
    name: &'static str,
    type_code: u32,
    length: u32,
    nullable: bool,
  ) -> Column {
    Column {
      name,
      type_code,
      length,
      nullable,
      array_kind: IC_ARRAY_KIND_FIXED,
      charset: 0,
    }
  }

  const COLUMNS: [Column; 8] = [
    column("id", IC_TYPE_INT, 1, false),
    column("val", IC_TYPE_INT, 1, true),
    Column {
      name: "name",
      type_code: IC_TYPE_VARCHAR,
      length: 32,
      nullable: true,
      array_kind: IC_ARRAY_KIND_SHORT_VARSIZE,
      charset: 8,
    },
    Column {
      charset: 8,
      ..column("code", IC_TYPE_CHAR, 4, true)
    },
    column("big", IC_TYPE_BIGUNSIGNED, 1, true),
    column("n", IC_TYPE_INT, 1, false),
    column("w", IC_TYPE_INT, 1, true),
    column("flags", table_props::IC_TYPE_BIT, 12, true),
  ];

  pub(super) fn table() -> Arc<TableDef> {
    table_with_disk(None)
  }

  /// The tests' table with column `disk`, if one is named, kept on
  /// disk.
  pub(super) fn table_with_disk(disk: Option<u32>) -> Arc<TableDef> {
    let mut w = PropertyWriter::new();
    w.add_string(IC_TP_TABLE_NAME, "db/def/interp_t");
    w.add_u32(IC_TP_COLUMN_COUNT, COLUMNS.len() as u32);
    let mut id: u32 = 0;
    while (id as usize) < COLUMNS.len() {
      let c = &COLUMNS[id as usize];
      w.add_string(IC_TP_COLUMN_NAME, c.name);
      w.add_u32(IC_TP_COLUMN_ID, id);
      w.add_u32(IC_TP_COLUMN_TYPE, c.type_code);
      w.add_u32(IC_TP_COLUMN_LENGTH, c.length);
      // Only id is in the key.
      w.add_u32(IC_TP_COLUMN_IN_KEY, (id == ID) as u32);
      w.add_u32(IC_TP_COLUMN_NULLABLE, c.nullable as u32);
      w.add_u32(IC_TP_COLUMN_PRECISION, c.charset << 16);
      w.add_u32(IC_TP_COLUMN_ARRAY_KIND, c.array_kind);
      if disk == Some(id) {
        w.add_u32(IC_TP_COLUMN_STORAGE, table_props::IC_STORAGE_DISK);
      }
      w.add_u32(IC_TP_COLUMN_END, 0);
      id += 1;
    }
    let info = parse_table_info(w.words()).expect("parsed");
    Arc::new(TableDef::new(info, None))
  }

  #[test]
  fn a_program_on_a_disk_column_says_it_uses_the_disk() {
    let t = table_with_disk(Some(W));
    // A condition on the disk column, though nothing reads it back.
    let mut b = ProgramBuilder::new(&t);
    let w = b.column(W);
    let five = b.integer(5);
    let above = b.compare(Cmp::Gt, w, five);
    assert!(b.finish(Some(above)).expect("program").uses_disk());
    // An assignment to it.
    let mut b = ProgramBuilder::new(&t);
    let one = b.integer(1);
    b.assign(W, one);
    assert!(b.finish(None).expect("program").uses_disk());
    // Only columns in memory: the memory alone.
    let mut b = ProgramBuilder::new(&t);
    let val = b.column(VAL);
    let five = b.integer(5);
    let above = b.compare(Cmp::Gt, val, five);
    assert!(!b.finish(Some(above)).expect("program").uses_disk());
    // A constant typed as the disk column reads nothing of the row.
    let rec = Record::default_for(&t, None).expect("record");
    let row = row_with(&rec, W, Some(&5i32.to_le_bytes()));
    let mut b = ProgramBuilder::new(&t);
    let val = b.column(VAL);
    let five = b.constant(&rec, &row, W);
    let above = b.compare(Cmp::Gt, val, five);
    assert!(!b.finish(Some(above)).expect("program").uses_disk());
    // The same over a table with no column on disk.
    let plain = table();
    let mut b = ProgramBuilder::new(&plain);
    let w = b.column(W);
    let five = b.integer(5);
    let above = b.compare(Cmp::Gt, w, five);
    assert!(!b.finish(Some(above)).expect("program").uses_disk());
  }

  /// A row of the default record with `bytes` in column `id`, or NULL
  /// there.
  fn row_with(rec: &Record, id: u32, bytes: Option<&[u8]>) -> Vec<u8> {
    let mut row = vec![0u8; rec.row_size() as usize];
    let position = rec.position_of(id).expect("position");
    match bytes {
      Some(bytes) => {
        let at = rec.field(position).expect("field").offset() as usize;
        row[at..at + bytes.len()].copy_from_slice(bytes);
      }
      None => rec.set_null(&mut row, position, true).expect("null"),
    }
    row
  }

  /// A builder, the record, and a constant of an INT column.
  struct Fixture {
    b: ProgramBuilder,
    rec: Record,
  }

  impl Fixture {
    fn new() -> Fixture {
      let t = table();
      let rec = Record::default_for(&t, None).expect("record");
      Fixture {
        b: ProgramBuilder::new(&t),
        rec,
      }
    }

    fn int(&mut self, column: u32, value: i32) -> Value {
      let row = row_with(&self.rec, column, Some(&value.to_le_bytes()));
      self.b.constant(&self.rec, &row, column)
    }

    fn null(&mut self, column: u32) -> Value {
      let row = row_with(&self.rec, column, None);
      self.b.constant(&self.rec, &row, column)
    }

    fn bytes(&mut self, column: u32, bytes: &[u8]) -> Value {
      let row = row_with(&self.rec, column, Some(bytes));
      self.b.constant(&self.rec, &row, column)
    }

    fn compare_int(&mut self, cmp: Cmp, column: u32, value: i32) -> Cond {
      let c = self.b.column(column);
      let k = self.int(column, value);
      self.b.compare(cmp, c, k)
    }
  }

  // MySQL's programs, as the captures have them (chapter 05 §9.6),
  // where ours come out the same.

  #[test]
  fn a_greater_than_is_mysqls() {
    // WHERE val > 190000 (scans2.pcap, frame 62075).
    let mut f = Fixture::new();
    let top = f.compare_int(Cmp::Gt, VAL, 190000);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [0x0004_5097, 0x0001_0004, 0x0002_e630, 0x12, 0x0272_0013]
    );
    assert!(!p.writes());
    assert_eq!(p.inputs(), 0);
  }

  #[test]
  fn a_between_is_mysqls() {
    // WHERE val BETWEEN 100 AND 30000 (scans2.pcap, frame 62918).
    let mut f = Fixture::new();
    let low = f.compare_int(Cmp::Ge, VAL, 100);
    let high = f.compare_int(Cmp::Le, VAL, 30000);
    let top = f.b.and(low, high);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0007_4097,
        0x0001_0004,
        0x0000_0064,
        0x0004_2097,
        0x0001_0004,
        0x0000_7530,
        0x12,
        0x0272_0013
      ]
    );
  }

  #[test]
  fn strings_are_sent_as_their_columns_are() {
    // WHERE name = 'r3' (scans2.pcap, frame 65578): with its length.
    let mut f = Fixture::new();
    let c = f.b.column(NAME);
    let k = f.bytes(NAME, b"\x02r3");
    let top = f.b.compare(Cmp::Eq, c, k);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [0x0004_1097, 0x0002_0003, 0x0033_7202, 0x12, 0x0272_0013]
    );
    // WHERE code = 'c3', CHAR(4) padded with spaces (interp.pcap,
    // frame 16462).
    let mut f = Fixture::new();
    let c = f.b.column(CODE);
    let k = f.bytes(CODE, b"c3  ");
    let top = f.b.compare(Cmp::Eq, c, k);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [0x0004_1097, 0x0003_0004, 0x2020_3363, 0x12, 0x0272_0013]
    );
  }

  /// Whether `words` accept a row whose flags are these.
  fn takes_flags(words: &[u32], flags: Option<i64>) -> bool {
    let row = [Some(1), None, None, None, None, Some(0), None, flags];
    let (code, _) = run_code(words, &row, &[0; 16]).expect("run");
    code.is_none()
  }

  #[test]
  fn a_test_of_bits_is_a_column_test_with_a_mask() {
    // flags, a BIT(12), has every bit of 0x005: the bits of the mask
    // past the column's twelfth are put out, and the test is the other
    // way round to the REFUSE, which a NULL goes to as well.
    let mut f = Fixture::new();
    let c = f.b.column(FLAGS);
    let mask = f.bytes(FLAGS, &0x0000_F005u32.to_le_bytes());
    let top = f.b.bit_test(BitTest::AllSet, c, mask);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [0x0004_9097, (FLAGS << 16) | 4, 0x005, 0x12, 0x0272_0013]
    );
    // Each test, and NOT of it, on the model: all of 0x005 set, some
    // of it, none of it, and a NULL, which is unknown to both.
    for (test, all, some, none) in [
      (BitTest::AllSet, true, false, false),
      (BitTest::NotAllSet, false, true, true),
      (BitTest::NoneSet, false, false, true),
      (BitTest::AnySet, true, true, false),
    ] {
      for not in [false, true] {
        let mut f = Fixture::new();
        let c = f.b.column(FLAGS);
        let mask = f.bytes(FLAGS, &5u32.to_le_bytes());
        let mut top = f.b.bit_test(test, c, mask);
        if not {
          top = f.b.not(top);
        }
        let p = f.b.finish(Some(top)).expect("finish");
        let said = format!("{:?} not {}", test, not);
        assert_eq!(takes_flags(p.words(), Some(0xF0F)), all != not, "{}", said);
        assert_eq!(
          takes_flags(p.words(), Some(0x804)),
          some != not,
          "{}",
          said
        );
        assert_eq!(
          takes_flags(p.words(), Some(0xFF0)),
          none != not,
          "{}",
          said
        );
        assert!(!takes_flags(p.words(), None), "{}", said);
      }
    }
    // In an OR a NULL goes on to the other term.
    let mut f = Fixture::new();
    let c = f.b.column(FLAGS);
    let mask = f.bytes(FLAGS, &5u32.to_le_bytes());
    let any = f.b.bit_test(BitTest::AnySet, c, mask);
    let none = f.b.is_null(c);
    let top = f.b.or(any, none);
    let p = f.b.finish(Some(top)).expect("finish");
    assert!(takes_flags(p.words(), None));
    assert!(takes_flags(p.words(), Some(1)));
    assert!(!takes_flags(p.words(), Some(2)));
    // A NULL mask is unknown for every row.
    let mut f = Fixture::new();
    let c = f.b.column(FLAGS);
    let mask = f.null(FLAGS);
    let top = f.b.bit_test(BitTest::NoneSet, c, mask);
    let p = f.b.finish(Some(top)).expect("finish");
    assert!(!takes_flags(p.words(), Some(0)));
    assert!(!takes_flags(p.words(), None));

    // What is no BIT column, no column, or no constant of its type.
    let refused = |make: &dyn Fn(&mut Fixture) -> Cond| {
      let mut f = Fixture::new();
      let top = make(&mut f);
      f.b.finish(Some(top)).map(|_| ()).map_err(|e| e.code)
    };
    assert_eq!(
      refused(&|f| {
        let c = f.b.column(VAL);
        let mask = f.int(VAL, 5);
        f.b.bit_test(BitTest::AnySet, c, mask)
      }),
      Err(err::IC_ERROR_NOT_SUPPORTED)
    );
    assert_eq!(
      refused(&|f| {
        let c = f.b.column(FLAGS);
        let mask = f.b.integer(5);
        f.b.bit_test(BitTest::AnySet, c, mask)
      }),
      Err(err::IC_ERROR_NOT_SUPPORTED)
    );
    assert_eq!(
      refused(&|f| {
        let c = f.b.integer(5);
        let mask = f.bytes(FLAGS, &5u32.to_le_bytes());
        f.b.bit_test(BitTest::AnySet, c, mask)
      }),
      Err(err::IC_ERROR_NOT_SUPPORTED)
    );
    assert_eq!(
      refused(&|f| {
        let c = f.b.column(FLAGS);
        let mask = f.int(VAL, 5);
        f.b.bit_test(BitTest::AnySet, c, mask)
      }),
      Err(err::IC_ERROR_NOT_COMPARABLE)
    );
  }

  #[test]
  fn a_like_is_mysqls() {
    // WHERE name LIKE 'r1%' (chapter 05 §9.6): the pattern bare, with
    // no length byte, and the test the other way round to the REFUSE.
    let mut f = Fixture::new();
    let c = f.b.column(NAME);
    let top = f.b.like(c, b"r1%");
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [0x0004_7097, 0x0002_0003, 0x0025_3172, 0x12, 0x0272_0013]
    );
    // NOT LIKE refuses what matches; a NULL name is refused by both.
    let mut f = Fixture::new();
    let c = f.b.column(NAME);
    let top = f.b.not_like(c, b"r1%");
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(p.words()[0], 0x0004_6097);
    // In an OR a term jumps to the ACCEPT when it holds, and a NULL
    // goes on: name LIKE 'a_' OR code NOT LIKE 'c%'.
    let mut f = Fixture::new();
    let name = f.b.column(NAME);
    let code = f.b.column(CODE);
    let x = f.b.like(name, b"a_");
    let y = f.b.not_like(code, b"c%");
    let top = f.b.or(x, y);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0007_60D7, // if name LIKE, to the ACCEPT; a NULL goes on
        0x0002_0002,
        0x0000_5F61,
        0x0004_70D7, // if code NOT LIKE, to the ACCEPT
        0x0003_0002,
        0x0000_2563,
        0x0272_0013,
        0x12,
      ]
    );
  }

  #[test]
  fn a_like_is_of_a_column_of_characters_and_a_pattern() {
    let refused = |make: fn(&mut Fixture) -> Cond| {
      let mut f = Fixture::new();
      let top = make(&mut f);
      f.b.finish(Some(top)).expect_err("refused").code
    };
    // An integer column, a value that is no column, and no pattern.
    assert_eq!(
      refused(|f| {
        let c = f.b.column(VAL);
        f.b.like(c, b"1%")
      }),
      err::IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(
      refused(|f| {
        let k = f.b.integer(1);
        f.b.like(k, b"1%")
      }),
      err::IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(
      refused(|f| {
        let c = f.b.column(NAME);
        f.b.not_like(c, b"")
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
    assert_eq!(
      refused(|f| {
        let c = f.b.column(NAME);
        f.b.like(c, &[b'a'; 0x1_0000])
      }),
      err::IC_ERROR_VALUE_TOO_LONG
    );
  }

  #[test]
  fn an_unsigned_64_bit_constant_is_mysqls() {
    // WHERE big >= 18446744073709551500 (interp.pcap, frame 17310).
    let mut f = Fixture::new();
    let c = f.b.column(BIG);
    let k = f.bytes(BIG, &18_446_744_073_709_551_500u64.to_le_bytes());
    let top = f.b.compare(Cmp::Ge, c, k);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0005_4097,
        0x0004_0008,
        0xffff_ff8c,
        0xffff_ffff,
        0x12,
        0x0272_0013
      ]
    );
  }

  #[test]
  fn null_tests_are_mysqls() {
    // WHERE name IS NULL (interp.pcap, frame 13922).
    let mut f = Fixture::new();
    let c = f.b.column(NAME);
    let top = f.b.is_null(c);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(p.words(), [0x0003_0019, 0x0002_0000, 0x12, 0x0272_0013]);
    // WHERE name IS NOT NULL AND val < 500 (frame 14765).
    let mut f = Fixture::new();
    let c = f.b.column(NAME);
    let some = f.b.is_not_null(c);
    let below = f.compare_int(Cmp::Lt, VAL, 500);
    let top = f.b.and(some, below);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0006_0018,
        0x0002_0000,
        0x0004_3097,
        0x0001_0004,
        0x0000_01f4,
        0x12,
        0x0272_0013
      ]
    );
  }

  #[test]
  fn a_column_pair_is_mysqls() {
    // WHERE val > id (interp.pcap, frame 15621).
    let mut f = Fixture::new();
    let val = f.b.column(VAL);
    let id = f.b.column(ID);
    let top = f.b.compare(Cmp::Gt, val, id);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(p.words(), [0x0003_509b, 0x0001_0000, 0x12, 0x0272_0013]);
  }

  #[test]
  fn an_or_is_mysqls() {
    // WHERE val = 10 OR name = 'r3' (interp.pcap, frame 19005).
    let mut f = Fixture::new();
    let ten = f.compare_int(Cmp::Eq, VAL, 10);
    let c = f.b.column(NAME);
    let k = f.bytes(NAME, b"\x02r3");
    let r3 = f.b.compare(Cmp::Eq, c, k);
    let top = f.b.or(ten, r3);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0007_00d7,
        0x0001_0004,
        0x0000_000a,
        0x0004_00d7,
        0x0002_0003,
        0x0033_7202,
        0x0272_0013,
        0x12
      ]
    );
  }

  #[test]
  fn a_not_becomes_an_or_one_jump_shorter_than_mysqls() {
    // WHERE NOT (val BETWEEN 100 AND 200) (interp.pcap, frame 18163):
    // val < 100 OR val > 200, the tests as MySQL's, without its jump.
    let mut f = Fixture::new();
    let low = f.compare_int(Cmp::Ge, VAL, 100);
    let high = f.compare_int(Cmp::Le, VAL, 200);
    let between = f.b.and(low, high);
    let top = f.b.not(between);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0007_40d7,
        0x0001_0004,
        0x0000_0064,
        0x0004_20d7,
        0x0001_0004,
        0x0000_00c8,
        0x0272_0013,
        0x12
      ]
    );
  }

  #[test]
  fn the_counter_adds_an_input_and_writes_back() {
    // big = big + input 0, as the AUTO_INCREMENT counter takes values.
    let mut f = Fixture::new();
    let big = f.b.column(BIG);
    let n = f.b.input(0);
    let sum = f.b.add(big, n);
    f.b.assign(BIG, sum);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(
      p.words(),
      [0x0004_0001, 0x0000_8079, 0x0000_0207, 0x0004_0002, 0x12]
    );
    assert!(p.writes());
    assert_eq!(p.inputs(), 1);
    let mut inputs = [0i64; 16];
    inputs[0] = 512;
    let mut out: Vec<u32> = Vec::new();
    p.inputs_into(&inputs, &mut out);
    assert_eq!(out, [0xffff_0004, 0xffa0_0008, 512, 0]);
    // A small integer is added as it stands.
    let mut f = Fixture::new();
    let big = f.b.column(BIG);
    let k = f.b.integer(512);
    let sum = f.b.add(big, k);
    f.b.assign(BIG, sum);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words(), [0x0004_0001, 0x0200_8007, 0x0004_0002, 0x12]);
    assert_eq!(p.inputs(), 0);
  }

  #[test]
  fn a_program_asks_whether_its_row_is_new() {
    // val = 1 on an insert, 2 on a row that was there: the type into
    // R0 and 2, an insert, into R1 before each test.
    let mut f = Fixture::new();
    let one = f.b.integer(1);
    let two = f.b.integer(2);
    let is_new = f.b.inserts();
    let was_there = f.b.not(is_new);
    f.b.assign_if(VAL, one, is_new);
    f.b.assign_if(VAL, two, was_there);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words()[0], 61);
    assert_eq!(p.words()[1], (2 << 16) | (1 << 6) | 4);
    assert!(p.writes());
    assert_eq!(p.inputs(), 0);
    // The model's row is always there.
    let row = [Some(1), Some(10), None, None, None, Some(0), None];
    let (accepted, writes) = run(p.words(), &row, &[0; 16]).expect("run");
    assert!(accepted);
    assert_eq!(writes, [(VAL, Some(2))]);
    // As a condition it is never unknown, and negates as any other.
    let mut f = Fixture::new();
    let is_new = f.b.inserts();
    let p = f.b.finish(Some(is_new)).expect("finish");
    assert!(!run(p.words(), &row, &[0; 16]).expect("run").0);
    let mut f = Fixture::new();
    let is_new = f.b.inserts();
    let was_there = f.b.not(is_new);
    let p = f.b.finish(Some(was_there)).expect("finish");
    assert!(run(p.words(), &row, &[0; 16]).expect("run").0);
  }

  #[test]
  fn a_constant_assigned_is_written_after_the_program() {
    let mut f = Fixture::new();
    let k = f.bytes(NAME, b"\x02r3");
    f.b.assign(NAME, k);
    let none = f.null(VAL);
    f.b.assign(VAL, none);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words(), [0x12]);
    assert_eq!(p.updates(), [0x0002_0003, 0x0033_7202, 0x0001_0000]);
    assert!(p.writes());
  }

  #[test]
  fn the_refusal_takes_the_operations_code() {
    let mut f = Fixture::new();
    let top = f.compare_int(Cmp::Gt, VAL, 190000);
    let p = f.b.finish(Some(top)).expect("finish");
    let mut out = vec![1];
    p.code_into(interp::IC_REFUSE_CONDITION, &mut out);
    assert_eq!(
      out,
      [1, 0x0004_5097, 0x0001_0004, 0x0002_e630, 0x12, 0x1d4c_0013]
    );
    out.clear();
    p.code_into(interp::IC_REFUSE_NO_ROW, &mut out);
    assert_eq!(out, p.words());
  }

  #[test]
  fn a_row_that_stops_the_scan_is_accepted_as_its_fragments_last() {
    // Stop after val > 100: the test jumps over the ACCEPT_LAST to the
    // ACCEPT where it does not hold.
    let mut f = Fixture::new();
    let stop = f.compare_int(Cmp::Gt, VAL, 100);
    f.b.stop_after(stop);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words(), [0x0004_5097, 0x0001_0004, 100, 0x16, 0x12]);
    assert!(!p.own_codes());
    assert!(!p.writes());
    assert!(p.stops());
    assert!(check_program(&p, &f.b.table, true, false).is_ok());
    assert!(check_program(&p, &f.b.table, false, false).is_ok());

    // Under a condition it is tested only once the row has passed, and
    // the refusal stands after both ends.
    let mut f = Fixture::new();
    let top = f.compare_int(Cmp::Gt, VAL, 10);
    let stop = f.compare_int(Cmp::Gt, VAL, 100);
    f.b.stop_after(stop);
    let p = f.b.finish(Some(top)).expect("finish");
    let n = p.words().len();
    assert_eq!(p.words()[n - 3..], [0x16, 0x12, 0x0272_0013]);
    let mut lasts = 0;
    for &word in p.words() {
      if word == 0x16 {
        lasts += 1;
      }
    }
    assert_eq!(lasts, 1);
    let run_on = |val: Option<i64>| {
      let row = [Some(1), val, None, None, None, Some(0), None];
      run(p.words(), &row, &[0; 16]).expect("run").0
    };
    assert!(!run_on(Some(10)));
    assert!(run_on(Some(11)));
    assert!(run_on(Some(101)));
    assert!(!run_on(None));

    // A condition that is always unknown never stops it.
    let mut f = Fixture::new();
    let c = f.b.column(VAL);
    let k = f.null(VAL);
    let unknown = f.b.compare(Cmp::Eq, c, k);
    f.b.stop_after(unknown);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words().last(), Some(&0x12));
  }

  #[test]
  fn a_key_operation_leaves_the_condition_to_stop_out() {
    // val > 10, stopping where val divided by input 0 is above 1: a
    // scan's code has the division and the last row's end.
    let build = |stops: bool| {
      let mut f = Fixture::new();
      let top = f.compare_int(Cmp::Gt, VAL, 10);
      if stops {
        let v = f.b.column(VAL);
        let by = f.b.input(0);
        let part = f.b.divide(v, by);
        let one = f.b.integer(1);
        let stop = f.b.compare(Cmp::Gt, part, one);
        f.b.stop_after(stop);
      }
      f.b.finish(Some(top)).expect("finish")
    };
    let stops = build(true);
    let plain = build(false);
    assert!(stops.stops());
    assert!(stops.words().contains(&0x16));
    for refusal in [interp::IC_REFUSE_NO_ROW, interp::IC_REFUSE_CONDITION] {
      // A key operation's is the program's without the condition.
      let mut key: Vec<u32> = Vec::new();
      stops.key_code_into(refusal, &mut key);
      let mut want: Vec<u32> = Vec::new();
      plain.code_into(refusal, &mut want);
      assert_eq!(key, want);
      assert!(!key.contains(&0x16));
      // A program with none has one code for both.
      let mut key: Vec<u32> = Vec::new();
      plain.key_code_into(refusal, &mut key);
      assert_eq!(key, want);
    }
    // The inputs are the whole program's, so one set serves both.
    assert_eq!(stops.inputs(), 1);
  }

  #[test]
  fn an_output_is_given_once_the_row_has_passed() {
    // Output 3 = val: the column into R0, and R0 out, before the
    // ACCEPT.
    let mut f = Fixture::new();
    let v = f.b.column(VAL);
    f.b.output(3, v);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words(), [(VAL << 16) | 1, 0x0003_803B, 0x12]);
    assert_eq!(p.outputs(), 0b1000);
    assert!(!p.writes());
    assert!(check_program(&p, &f.b.table, false, true).is_ok());
    assert!(check_program(&p, &f.b.table, false, false).is_ok());

    // Under a condition the outputs come after its tests, and before
    // the assignments, so the val given is the row's own: the output's
    // word stands before the column's write.
    let mut f = Fixture::new();
    let top = f.compare_int(Cmp::Gt, VAL, 10);
    let v = f.b.column(VAL);
    let one = f.b.integer(1);
    let sum = f.b.add(v, one);
    let given = f.b.input(2);
    f.b.assign(VAL, sum);
    f.b.output(0, v);
    f.b.output(15, given);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(p.outputs(), 0b1000_0000_0000_0001);
    assert_eq!(p.inputs(), 0b100);
    let mut first_output = 0;
    let mut write = 0;
    for (at, &word) in p.words().iter().enumerate() {
      if word == 0x0000_803B && first_output == 0 {
        first_output = at;
      }
      if word == ((VAL << 16) | 2) {
        write = at;
      }
    }
    assert!(first_output > 0 && write > first_output, "{:x?}", p.words());
    let row = [Some(1), Some(11), None, None, None, Some(0), None];
    let (accepted, writes) = run(p.words(), &row, &[0; 16]).expect("run");
    assert!(accepted);
    assert_eq!(writes, [(VAL, Some(12))]);
    // A program without them has none.
    let mut f = Fixture::new();
    let top = f.compare_int(Cmp::Gt, VAL, 10);
    assert_eq!(f.b.finish(Some(top)).expect("finish").outputs(), 0);
  }

  #[test]
  fn an_output_is_one_of_sixteen_and_given_once() {
    let mut f = Fixture::new();
    let v = f.b.column(VAL);
    f.b.output(16, v);
    let e = f.b.finish(None).expect_err("no such output");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);

    let mut f = Fixture::new();
    let v = f.b.column(VAL);
    f.b.output(4, v);
    f.b.output(4, v);
    let e = f.b.finish(None).expect_err("given twice");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);

    let mut f = Fixture::new();
    f.b.output(4, Value::from_u32(9));
    let e = f.b.finish(None).expect_err("no such value");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
  }

  #[test]
  fn a_program_stops_a_scan_on_one_condition_of_its_own() {
    let mut f = Fixture::new();
    let above = f.compare_int(Cmp::Gt, VAL, 100);
    let below = f.compare_int(Cmp::Lt, VAL, 5);
    f.b.stop_after(above);
    f.b.stop_after(below);
    let e = f.b.finish(None).expect_err("two");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);

    let mut f = Fixture::new();
    f.b.stop_after(Cond::from_u32(7));
    let e = f.b.finish(None).expect_err("no such condition");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
  }

  #[test]
  fn each_check_refuses_with_its_own_code_after_the_rest() {
    // Unless val > 100 refuse with 6001, unless val < 30000 with 6002:
    // each test jumps to its own REFUSE, which stand after the ACCEPT
    // in the order of the checks.
    let mut f = Fixture::new();
    let above = f.compare_int(Cmp::Gt, VAL, 100);
    let below = f.compare_int(Cmp::Lt, VAL, 30000);
    f.b.refuse_unless(above, 6001);
    f.b.refuse_unless(below, 6002);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0007_5097,
        0x0001_0004,
        0x0000_0064,
        0x0005_3097,
        0x0001_0004,
        0x0000_7530,
        0x12,
        0x1771_0013,
        0x1772_0013
      ]
    );
    assert!(p.own_codes());
    assert!(!p.writes());
  }

  #[test]
  fn a_check_refuses_where_its_condition_is_true_when_asked() {
    // If val > 100 refuse with 6001: the test jumps to the REFUSE
    // where it holds, and a NULL val goes on to the ACCEPT.
    let mut f = Fixture::new();
    let above = f.compare_int(Cmp::Gt, VAL, 100);
    f.b.refuse_if(above, 6001);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words().len(), 5);
    assert_eq!(p.words()[3], 0x12);
    assert_eq!(p.words()[4], 0x1771_0013);
    assert!(p.own_codes());
    // Over conditions of every shape and rows with NULLs: a row is
    // refused by `refuse_if` where the condition is true, and by
    // `refuse_unless` where it is not, an unknown one among them.
    let domain: [Option<i64>; 4] = [None, Some(-1), Some(0), Some(2)];
    let mut rows: Vec<Row> = Vec::new();
    for val in domain {
      for n in [-1, 0, 2] {
        for w in domain {
          let mut row: Row = [None; 7];
          row[ID as usize] = Some(0);
          row[VAL as usize] = val;
          row[N as usize] = Some(n);
          row[W as usize] = w;
          rows.push(row);
        }
      }
    }
    let mut g = Gen {
      state: 0x1234_5678_9ABC_DEF1,
    };
    let inputs = [1i64; 16];
    let mut unknown: u32 = 0;
    let mut round: u32 = 0;
    while round < 200 {
      round += 1;
      let when = round % 2 == 0;
      let mut f = Fixture::new();
      let c = g.cond(&mut f, 0);
      if when {
        f.b.refuse_if(c, 6001);
      } else {
        f.b.refuse_unless(c, 6001);
      }
      let program = match f.b.finish(None) {
        Ok(program) => program,
        Err(e) if e.code == err::IC_ERROR_CONDITION_TOO_COMPLEX => continue,
        Err(e) => panic!("round {}: error {}", round, e.code),
      };
      for row in &rows {
        let (accepted, _) = run(program.words(), row, &inputs)
          .unwrap_or_else(|e| panic!("round {}: {}", round, e));
        let truth = truth_of(&f.b, c, row, &inputs);
        if truth.is_none() {
          unknown += 1;
          assert_eq!(accepted, when, "round {}, row {:?}", round, row);
        }
        let refused = (truth == Some(true)) == when;
        assert_eq!(accepted, !refused, "round {}, row {:?}", round, row);
      }
    }
    assert!(unknown > 100, "{}", unknown);
    // A code that is not the application's is refused here too.
    let mut f = Fixture::new();
    let above = f.compare_int(Cmp::Gt, VAL, 100);
    f.b.refuse_if(above, 7500);
    assert_eq!(
      f.b.finish(None).expect_err("code").code,
      err::IC_ERROR_BAD_PROGRAM
    );
  }

  #[test]
  fn a_checks_code_is_kept_whatever_the_operations() {
    // A check before a condition: the condition's refusal takes the
    // operation's code, the check's keeps its own.
    let mut f = Fixture::new();
    let above = f.compare_int(Cmp::Gt, VAL, 100);
    f.b.refuse_unless(above, 6999);
    let top = f.compare_int(Cmp::Gt, VAL, 190000);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0008_5097,
        0x0001_0004,
        0x0000_0064,
        0x0004_5097,
        0x0001_0004,
        0x0002_e630,
        0x12,
        0x0272_0013,
        0x1b57_0013
      ]
    );
    let mut out = Vec::new();
    p.code_into(interp::IC_REFUSE_CONDITION, &mut out);
    assert_eq!(out[7], 0x1d4c_0013);
    assert_eq!(out[8], 0x1b57_0013);
    assert_eq!(out[..7], p.words()[..7]);
    out.clear();
    p.code_into(interp::IC_REFUSE_NO_ROW, &mut out);
    assert_eq!(out, p.words());
    // A check on an OR: the terms but the last skip past when true.
    let mut f = Fixture::new();
    let low = f.compare_int(Cmp::Lt, VAL, 100);
    let high = f.compare_int(Cmp::Gt, VAL, 30000);
    let either = f.b.or(low, high);
    f.b.refuse_unless(either, 6001);
    let p = f.b.finish(None).expect("finish");
    assert_eq!(p.words().len(), 8);
    assert_eq!(p.words()[6], 0x12);
    assert_eq!(p.words()[7], 0x1771_0013);
  }

  #[test]
  fn a_check_takes_only_a_code_of_the_applications_own() {
    for code in [0, 626, 899, 5999, 7000, 7500, 70_000] {
      let mut f = Fixture::new();
      let above = f.compare_int(Cmp::Gt, VAL, 100);
      f.b.refuse_unless(above, code);
      let e = f.b.finish(None).expect_err("code");
      assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM, "code {}", code);
    }
    // The whole of the range NDB keeps for programs is the
    // application's, its first code and its last.
    for code in [6000, 6999] {
      let mut f = Fixture::new();
      let above = f.compare_int(Cmp::Gt, VAL, 100);
      f.b.refuse_unless(above, code);
      assert!(f.b.finish(None).is_ok(), "code {}", code);
    }
    // A condition the builder did not make.
    let mut f = Fixture::new();
    f.b.refuse_unless(Cond::from_u32(7), 6001);
    let e = f.b.finish(None).expect_err("condition");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
    // A scan would end on the code, so it refuses the program; a key
    // operation takes it.
    let t = table();
    let mut f = Fixture::new();
    let above = f.compare_int(Cmp::Gt, VAL, 100);
    f.b.refuse_unless(above, 6001);
    let p = f.b.finish(None).expect("finish");
    let e = check_program(&p, &t, false, true).expect_err("scan");
    assert_eq!(e.code, err::IC_ERROR_NOT_SUPPORTED);
    assert!(check_program(&p, &t, true, false).is_ok());
    assert!(check_program(&p, &t, false, false).is_ok());
    // Without checks a program has no codes of its own.
    let mut f = Fixture::new();
    let top = f.compare_int(Cmp::Gt, VAL, 100);
    let p = f.b.finish(Some(top)).expect("finish");
    assert!(!p.own_codes());
  }

  #[test]
  fn bitwise_values_are_worked_out_in_registers() {
    // (val AND 12) = 8: val into register 0, the integer in the
    // instruction, 8 into register 1.
    let mut f = Fixture::new();
    let c = f.b.column(VAL);
    let mask = f.b.integer(12);
    let masked = f.b.bit_and(c, mask);
    let eight = f.b.integer(8);
    let top = f.b.compare(Cmp::Eq, masked, eight);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0001_0001, // r0 = val
        0x000C_8020, // r0 = r0 AND 12, instruction 96
        0x0008_0044, // r1 = 8
        0x0003_000A, // if r0 is NULL, to the refusal
        0x0002_020D, // if r0 <> r1, to the refusal
        0x12,
        0x0272_0013,
      ]
    );
    let inputs = [0i64; 16];
    let row =
      |val: Option<i64>| [Some(1), val, None, None, None, Some(0), None];
    assert_eq!(
      run(p.words(), &row(Some(10)), &inputs).map(|r| r.0),
      Ok(true)
    );
    assert_eq!(
      run(p.words(), &row(Some(6)), &inputs).map(|r| r.0),
      Ok(false)
    );
    assert_eq!(run(p.words(), &row(None), &inputs).map(|r| r.0), Ok(false));
  }

  #[test]
  fn each_bitwise_value_is_assigned_as_sql_has_it() {
    // w = the value of val and n; NULL where val is.
    type Make = fn(&mut ProgramBuilder, Value, Value) -> Value;
    let assign = |make: Make, val: Option<i64>, n: i64| {
      let mut f = Fixture::new();
      let x = f.b.column(VAL);
      let y = f.b.column(N);
      let v = make(&mut f.b, x, y);
      f.b.assign(W, v);
      let p = f.b.finish(None).expect("finish");
      let row = [Some(1), val, None, None, None, Some(n), None];
      run(p.words(), &row, &[0i64; 16]).map(|(_, w)| w[0].1)
    };
    let val = Some(0b1100);
    assert_eq!(assign(|b, x, y| b.bit_and(x, y), val, 0b1010), Ok(Some(8)));
    assert_eq!(assign(|b, x, y| b.bit_or(x, y), val, 0b1010), Ok(Some(14)));
    assert_eq!(assign(|b, x, y| b.bit_xor(x, y), val, 0b1010), Ok(Some(6)));
    assert_eq!(assign(|b, x, _| b.bit_not(x), val, 0), Ok(Some(!12)));
    assert_eq!(assign(|b, x, y| b.shift_left(x, y), val, 3), Ok(Some(96)));
    assert_eq!(assign(|b, x, y| b.shift_right(x, y), val, 2), Ok(Some(3)));
    assert_eq!(
      assign(|b, x, y| b.shift_right(x, y), Some(-12), 2),
      Ok(Some(-3))
    );
    assert_eq!(assign(|b, x, y| b.bit_and(x, y), None, 1), Ok(None));
    assert_eq!(assign(|b, x, _| b.bit_not(x), None, 1), Ok(None));
    // Nested, with integers: ((val XOR 5) << 2) OR 1, and a mask too
    // wide for the instruction's field, which goes by a register.
    let nested: Make = |b, x, _| {
      let five = b.integer(5);
      let two = b.integer(2);
      let one = b.integer(1);
      let mixed = b.bit_xor(x, five);
      let shifted = b.shift_left(mixed, two);
      b.bit_or(shifted, one)
    };
    assert_eq!(assign(nested, val, 0), Ok(Some(((12 ^ 5) << 2) | 1)));
    let wide: Make = |b, x, _| {
      let mask = b.integer(0x1_0000);
      b.bit_or(x, mask)
    };
    assert_eq!(assign(wide, val, 0), Ok(Some(0x1_000C)));
    // A count of bits the row gives that is none fails the operation;
    // an integer that is none fails the finish.
    assert_eq!(
      assign(|b, x, y| b.shift_left(x, y), val, 64),
      Err("891".to_string())
    );
    for count in [-1i64, 64] {
      let mut f = Fixture::new();
      let x = f.b.column(VAL);
      let k = f.b.integer(count);
      let v = f.b.shift_right(x, k);
      f.b.assign(W, v);
      let e = f.b.finish(None).expect_err("count");
      assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM, "count {}", count);
    }
  }

  #[test]
  fn arithmetic_is_worked_out_in_registers() {
    // (val × 3) % n = 1: val into register 0, the 3 in the
    // instruction, n into register 1.
    let mut f = Fixture::new();
    let c = f.b.column(VAL);
    let three = f.b.integer(3);
    let product = f.b.multiply(three, c);
    let n = f.b.column(N);
    let over = f.b.remainder(product, n);
    let one = f.b.integer(1);
    let top = f.b.compare(Cmp::Eq, over, one);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(
      p.words()[..4],
      [
        0x0001_0001, // r0 = val
        0x0003_801E, // r0 = r0 × 3, instruction 94
        0x0005_0041, // r1 = n
        0x0000_0223, // r0 = what is over of r0 ÷ r1, instruction 35
      ]
    );
    let inputs = [0i64; 16];
    let row = |val: Option<i64>, n: i64| {
      [Some(1), val, None, None, None, Some(n), None]
    };
    let ran = |val, n| run(p.words(), &row(val, n), &inputs).map(|r| r.0);
    assert_eq!(ran(Some(5), 7), Ok(true));
    assert_eq!(ran(Some(4), 7), Ok(false));
    assert_eq!(ran(None, 7), Ok(false));
    assert_eq!(ran(Some(5), 0), Err("887".to_string()));
  }

  #[test]
  fn each_value_of_arithmetic_is_assigned_as_sql_has_it() {
    // w = the value of val and n; NULL where val is.
    type Make = fn(&mut ProgramBuilder, Value, Value) -> Value;
    let assign = |make: Make, val: Option<i64>, n: i64| {
      let mut f = Fixture::new();
      let x = f.b.column(VAL);
      let y = f.b.column(N);
      let v = make(&mut f.b, x, y);
      f.b.assign(W, v);
      let p = f.b.finish(None).expect("finish");
      let row = [Some(1), val, None, None, None, Some(n), None];
      run(p.words(), &row, &[0i64; 16]).map(|(_, w)| w[0].1)
    };
    let val = Some(45);
    assert_eq!(assign(|b, x, y| b.multiply(x, y), val, -7), Ok(Some(-315)));
    assert_eq!(assign(|b, x, y| b.divide(x, y), val, 7), Ok(Some(6)));
    assert_eq!(assign(|b, x, y| b.remainder(x, y), val, 7), Ok(Some(3)));
    assert_eq!(assign(|b, x, y| b.divide(x, y), Some(-45), 7), Ok(Some(-6)));
    assert_eq!(
      assign(|b, x, y| b.remainder(x, y), Some(-45), 7),
      Ok(Some(-3))
    );
    assert_eq!(assign(|b, x, y| b.multiply(x, y), None, 7), Ok(None));
    assert_eq!(assign(|b, x, y| b.divide(x, y), None, 0), Ok(None));
    // Nested, with integers: ((val × 100) ÷ 7) % 500, and a factor
    // too wide for the instruction's field, or below 0, which goes by
    // a register.
    let nested: Make = |b, x, _| {
      let hundred = b.integer(100);
      let seven = b.integer(7);
      let half = b.integer(500);
      let product = b.multiply(x, hundred);
      let share = b.divide(product, seven);
      b.remainder(share, half)
    };
    assert_eq!(assign(nested, val, 0), Ok(Some(45 * 100 / 7 % 500)));
    let wide: Make = |b, x, _| {
      let factor = b.integer(0x1_0000);
      b.multiply(factor, x)
    };
    assert_eq!(assign(wide, val, 0), Ok(Some(45 << 16)));
    let negative: Make = |b, x, _| {
      let divisor = b.integer(-7);
      b.divide(x, divisor)
    };
    assert_eq!(assign(negative, val, 0), Ok(Some(-6)));
    // A divisor of 0 the row gives fails the operation, as a product
    // that does not fit does; an integer of 0 fails the finish.
    assert_eq!(
      assign(|b, x, y| b.divide(x, y), val, 0),
      Err("887".to_string())
    );
    assert_eq!(
      assign(|b, x, y| b.remainder(x, y), val, 0),
      Err("887".to_string())
    );
    assert_eq!(
      assign(|b, x, y| b.multiply(x, y), Some(i64::MAX), 2),
      Err("854".to_string())
    );
    for divides in [false, true] {
      let mut f = Fixture::new();
      let x = f.b.column(VAL);
      let zero = f.b.integer(0);
      let v = if divides {
        f.b.divide(x, zero)
      } else {
        f.b.remainder(x, zero)
      };
      f.b.assign(W, v);
      let e = f.b.finish(None).expect_err("divisor");
      assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
    }
  }

  #[test]
  fn a_division_whose_answer_is_not_needed_is_still_worked_out() {
    // 6 divided is never NULL, so IS NOT NULL is known to hold; the
    // division is made all the same, and a divisor of 0 fails as it
    // would in any other place. So does a product that does not fit.
    let build = |op: MathOp, by: fn(&mut ProgramBuilder) -> Value| {
      let mut f = Fixture::new();
      let six = f.b.integer(6);
      let by = by(&mut f.b);
      let v = match op {
        MathOp::Multiply => f.b.multiply(six, by),
        MathOp::Divide => f.b.divide(six, by),
        MathOp::Remainder => f.b.remainder(six, by),
      };
      let top = f.b.is_not_null(v);
      f.b.finish(Some(top))
    };
    let row = [Some(1), Some(1), None, None, None, Some(0), None];
    let mut inputs = [0i64; 16];
    for op in [MathOp::Divide, MathOp::Remainder] {
      let e = build(op, |b| b.integer(0)).expect_err("the divisor");
      assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
      let p = build(op, |b| b.input(2)).expect("finish");
      assert_eq!(p.inputs(), 0b100);
      inputs[2] = 4;
      assert_eq!(run(p.words(), &row, &inputs).map(|r| r.0), Ok(true));
      inputs[2] = 0;
      let ran = run(p.words(), &row, &inputs).map(|r| r.0);
      assert_eq!(ran, Err("887".to_string()));
    }
    let p = build(MathOp::Multiply, |b| b.input(2)).expect("finish");
    inputs[2] = 4;
    assert_eq!(run(p.words(), &row, &inputs).map(|r| r.0), Ok(true));
    inputs[2] = i64::MAX;
    let ran = run(p.words(), &row, &inputs).map(|r| r.0);
    assert_eq!(ran, Err("854".to_string()));
    // And a sum: 6 and the greatest number are more than 64 bits hold.
    for add in [true, false] {
      let mut f = Fixture::new();
      let six = f.b.integer(if add { 6 } else { -6 });
      let n = f.b.input(2);
      let sum = if add {
        f.b.add(six, n)
      } else {
        f.b.subtract(six, n)
      };
      let top = f.b.is_not_null(sum);
      let p = f.b.finish(Some(top)).expect("finish");
      assert_eq!(p.inputs(), 0b100);
      inputs[2] = 4;
      assert_eq!(run(p.words(), &row, &inputs).map(|r| r.0), Ok(true));
      inputs[2] = i64::MAX;
      let ran = run(p.words(), &row, &inputs).map(|r| r.0);
      assert_eq!(ran, Err("854".to_string()));
    }
  }

  #[test]
  fn a_shift_whose_answer_is_not_needed_is_still_worked_out() {
    // 1 shifted is never NULL, so IS NOT NULL is known to hold; the
    // shift is made all the same, and a count that is none fails as it
    // would in any other place.
    let build = |count: fn(&mut ProgramBuilder) -> Value, compared: bool| {
      let mut f = Fixture::new();
      let one = f.b.integer(1);
      let by = count(&mut f.b);
      let shifted = f.b.shift_left(one, by);
      let top = if compared {
        let null = f.null(VAL);
        f.b.compare(Cmp::Eq, shifted, null)
      } else {
        f.b.is_not_null(shifted)
      };
      f.b.finish(Some(top))
    };
    let row = [Some(1), Some(1), None, None, None, Some(0), None];
    let mut inputs = [0i64; 16];
    for compared in [false, true] {
      // An integer that is no count fails the finish.
      let e = build(|b| b.integer(64), compared).expect_err("the count");
      assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
      // A count from an input is sent, and decides at the row.
      let p = build(|b| b.input(2), compared).expect("finish");
      assert_eq!(p.inputs(), 0b100);
      inputs[2] = 3;
      let ran = run(p.words(), &row, &inputs).map(|r| r.0);
      assert_eq!(ran, Ok(!compared), "compared {}", compared);
      inputs[2] = 64;
      let ran = run(p.words(), &row, &inputs).map(|r| r.0);
      assert_eq!(ran, Err("891".to_string()), "compared {}", compared);
    }
    // A value that cannot fail is left out as before.
    let mut f = Fixture::new();
    let n = f.b.input(2);
    let seven = f.b.integer(7);
    let masked = f.b.bit_and(n, seven);
    let top = f.b.is_not_null(masked);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(p.words(), [0x12, 0x0272_0013]);
    assert_eq!(p.inputs(), 0);
  }

  #[test]
  fn a_program_too_long_for_its_checks_is_called_too_long() {
    // A check is three words and its refusal one; with the acceptance
    // 7 999 checks are 31 997 words, 8 000 are 32 001.
    let build = |checks: u32| {
      let mut f = Fixture::new();
      let above = f.compare_int(Cmp::Gt, VAL, 100);
      let mut i: u32 = 0;
      while i < checks {
        f.b.refuse_unless(above, 6001 + i % 999);
        i += 1;
      }
      f.b.finish(None)
    };
    let p = build(7_999).expect("the longest");
    assert_eq!(p.words().len(), 31_997);
    assert_eq!(p.words()[31_996], (6001 + 7_998 % 999) << 16 | 0x13);
    let e = build(8_000).expect_err("one more");
    assert_eq!(e.code, err::IC_ERROR_CONDITION_TOO_COMPLEX);
    // A program whose length is found only at the end, and which has
    // a jump too far besides: 8000 checks known to hold are a refusal
    // each and nothing before it, and 8300 comparisons after them are
    // 24 900 words, so no comparison sees more than 32 000 while it is
    // compiled. The 16 300 refusals make 41 201, and the first
    // comparison's is 32 901 words on. It is called too long, not for
    // its jump.
    let mut f = Fixture::new();
    let one = f.b.integer(1);
    let holds = f.b.is_not_null(one);
    let above = f.compare_int(Cmp::Gt, VAL, 100);
    for _ in 0..8_000 {
      f.b.refuse_unless(holds, 6001);
    }
    for _ in 0..8_300 {
      f.b.refuse_unless(above, 6002);
    }
    let e = f.b.finish(None).expect_err("a jump too far");
    assert_eq!(e.code, err::IC_ERROR_CONDITION_TOO_COMPLEX);
  }

  #[test]
  fn a_scans_section_has_the_inputs_before_the_reads() {
    let mut f = Fixture::new();
    let c = f.b.column(VAL);
    let k = f.b.input(1);
    let top = f.b.compare(Cmp::Gt, c, k);
    let p = f.b.finish(Some(top)).expect("finish");
    let mut inputs = [0i64; 16];
    inputs[1] = -5;
    let mut out = vec![9];
    scan_section_into(&p, &inputs, &[0xfff0_0007], &mut out);
    let code = p.words();
    let mut want = vec![5, code.len() as u32, 0, 0, 0];
    want.extend_from_slice(&[0xffff_0004, 0xffa1_0008, 0xffff_fffb]);
    want.extend_from_slice(&[0xffff_ffff, 0xfff0_0007]);
    want.extend_from_slice(code);
    assert_eq!(out, want);
    // Another table's program, or one that writes, is refused.
    let t = table();
    assert!(check_program(&p, &t, false, true).is_ok());
    let mut f = Fixture::new();
    let k = f.b.integer(1);
    f.b.assign(VAL, k);
    let writes = f.b.finish(None).expect("finish");
    let e = check_program(&writes, &t, false, true).expect_err("writes");
    assert_eq!(e.code, err::IC_ERROR_NOT_SUPPORTED);
    assert!(check_program(&writes, &t, true, false).is_ok());
  }

  #[test]
  fn what_cannot_be_compiled_is_refused_at_the_finish() {
    // A constant of another type.
    let mut f = Fixture::new();
    let c = f.b.column(VAL);
    let k = f.bytes(BIG, &1u64.to_le_bytes());
    let top = f.b.compare(Cmp::Eq, c, k);
    let e = f.b.finish(Some(top)).expect_err("types");
    assert_eq!(e.code, err::IC_ERROR_NOT_COMPARABLE);
    // A string through registers.
    let mut f = Fixture::new();
    let c = f.b.column(NAME);
    let k = f.b.input(0);
    let top = f.b.compare(Cmp::Eq, c, k);
    let e = f.b.finish(Some(top)).expect_err("string");
    assert_eq!(e.code, err::IC_ERROR_NOT_SUPPORTED);
    // No such column, no such input, a value from another builder.
    let mut f = Fixture::new();
    f.b.column(99);
    let e = f.b.finish(None).expect_err("column");
    assert_eq!(e.code, err::IC_ERROR_NO_SUCH_FIELD);
    let mut f = Fixture::new();
    f.b.input(16);
    let e = f.b.finish(None).expect_err("input");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
    let mut f = Fixture::new();
    let c = f.b.column(VAL);
    f.b.is_null(Value(c.0 + 1));
    let e = f.b.finish(None).expect_err("value");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
    let e = f.b.finish(Some(Cond(7))).expect_err("cond");
    assert_eq!(e.code, err::IC_ERROR_BAD_PROGRAM);
    // Nine registers at once.
    let mut f = Fixture::new();
    let mut v = f.b.input(0);
    let mut i: u32 = 1;
    while i < 9 {
      let next = f.b.input(i);
      v = f.b.add(next, v);
      i += 1;
    }
    let c = f.b.column(VAL);
    let top = f.b.compare(Cmp::Eq, c, v);
    let e = f.b.finish(Some(top)).expect_err("registers");
    assert_eq!(e.code, err::IC_ERROR_CONDITION_TOO_COMPLEX);
    // A condition that doubles at every step.
    let mut f = Fixture::new();
    let mut top = f.compare_int(Cmp::Eq, VAL, 1);
    let mut i: u32 = 0;
    while i < 40 {
      top = f.b.and(top, top);
      i += 1;
    }
    let e = f.b.finish(Some(top)).expect_err("doubling");
    assert_eq!(e.code, err::IC_ERROR_CONDITION_TOO_COMPLEX);
    // A column assigned twice, a string from registers.
    let mut f = Fixture::new();
    let k = f.b.integer(1);
    f.b.assign(VAL, k);
    f.b.assign(VAL, k);
    let e = f.b.finish(None).expect_err("twice");
    assert_eq!(e.code, err::IC_ERROR_FIELD_ALREADY_DEFINED);
    // Under conditions it may be, though not with one that always is.
    let mut f = Fixture::new();
    let k = f.b.integer(1);
    let is_new = f.b.inserts();
    let was_there = f.b.not(is_new);
    f.b.assign_if(VAL, k, is_new);
    f.b.assign_if(VAL, k, was_there);
    assert!(f.b.finish(None).is_ok());
    let mut f = Fixture::new();
    let k = f.b.integer(1);
    let is_new = f.b.inserts();
    f.b.assign_if(VAL, k, is_new);
    f.b.assign(VAL, k);
    let e = f.b.finish(None).expect_err("always and under a condition");
    assert_eq!(e.code, err::IC_ERROR_FIELD_ALREADY_DEFINED);
    let mut f = Fixture::new();
    let k = f.b.integer(1);
    f.b.assign(NAME, k);
    let e = f.b.finish(None).expect_err("string");
    assert_eq!(e.code, err::IC_ERROR_NOT_SUPPORTED);
  }

  #[test]
  fn known_terms_are_settled_before_the_row() {
    // n is NOT NULL: n IS NULL never holds, and a comparison with a
    // NULL constant is unknown, so the program refuses at once.
    let mut f = Fixture::new();
    let n = f.b.column(N);
    let never = f.b.is_null(n);
    let c = f.b.column(VAL);
    let k = f.null(VAL);
    let unknown = f.b.compare(Cmp::Eq, c, k);
    let top = f.b.or(never, unknown);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(p.words(), [0x0272_0013, 0x12]);
    // NOT of the unknown stays unknown.
    let mut f = Fixture::new();
    let c = f.b.column(VAL);
    let k = f.null(VAL);
    let unknown = f.b.compare(Cmp::Eq, c, k);
    let top = f.b.not(unknown);
    let p = f.b.finish(Some(top)).expect("finish");
    assert_eq!(p.words(), [0x0002_0009, 0x12, 0x0272_0013]);
  }

  // ---- The programs run, on a model of the interpreter ----

  /// A row of the INT columns the model runs on; the others are never
  /// read.
  type Row = [Option<i64>; 7];

  /// The columns a program wrote, and what.
  pub(super) type Writes = Vec<(u32, Option<i64>)>;

  /// Run `words` on `row`: whether it accepts, and what it writes.
  /// Every instruction the compiler makes is here, as chapter 05 §9
  /// describes it; anything else, and a NULL register compared, is an
  /// error.
  pub(super) fn run(
    words: &[u32],
    row: &[Option<i64>],
    inputs: &[i64; 16],
  ) -> Result<(bool, Writes), String> {
    let (refused, writes) = run_code(words, row, inputs)?;
    Ok((refused.is_none(), writes))
  }

  /// As [`run`], saying the code a program refuses with, `None` where
  /// it accepts. A program that runs more than 16 000 instructions is
  /// ended as the data node ends it, with 886; the model counts each as
  /// one, where the data node counts a column test for more.
  pub(super) fn run_code(
    words: &[u32],
    row: &[Option<i64>],
    inputs: &[i64; 16],
  ) -> Result<(Option<u32>, Writes), String> {
    let mut regs: [Option<i64>; 8] = [None; 8];
    // True for a register whose value is unsigned: one loaded from 1,
    // 2 or 4 bytes of memory, and what is worked out from one where it
    // is not below 0. A column is read as signed here.
    let mut uns: [bool; 8] = [false; 8];
    // The memory, zeroed, which the data node's is not.
    let mut mem: Vec<u8> = vec![0u8; 65_536];
    let mut writes: Writes = Vec::new();
    let mut pc: usize = 0;
    let mut steps: u32 = 0;
    loop {
      steps += 1;
      if steps > 16_000 {
        return Err("886".to_string());
      }
      if pc >= words.len() {
        return Err(format!("ran off at {}", pc));
      }
      let w = words[pc];
      let insn = (w & 0x3F) | (((w >> 15) & 1) << 6);
      let r1 = ((w >> 6) & 7) as usize;
      let r2 = ((w >> 9) & 7) as usize;
      let r3 = ((w >> 12) & 7) as usize;
      let r4 = ((w >> 16) & 7) as usize;
      let field = w >> 16;
      let distance = ((w >> 16) & 0x7FFF) as usize;
      // Bit 31 makes a jump's distance one backwards.
      let target = if w >> 31 == 1 {
        pc.wrapping_sub(distance)
      } else {
        pc + distance
      };
      match insn {
        1 => {
          regs[r1] = row[field as usize];
          uns[r1] = false;
          pc += 1;
        }
        2 => {
          writes.push((field, regs[r1]));
          pc += 1;
        }
        3 => {
          regs[r1] = None;
          uns[r1] = false;
          pc += 1;
        }
        4 => {
          regs[r1] = Some(field as i64);
          uns[r1] = false;
          pc += 1;
        }
        5 => {
          regs[r1] = Some(words[pc + 1] as i64);
          uns[r1] = false;
          pc += 2;
        }
        6 => {
          let value = words[pc + 1] as u64 | ((words[pc + 2] as u64) << 32);
          regs[r1] = Some(value as i64);
          uns[r1] = false;
          pc += 3;
        }
        7 | 8 => {
          let either = uns[r1] || uns[r2];
          regs[r4] = match (regs[r1], regs[r2]) {
            (Some(a), Some(b)) => Some(sum_op(insn == 7, a, b)?),
            _ => None,
          };
          uns[r4] = either && regs[r4].is_some_and(|v| v >= 0);
          pc += 1;
        }
        71 | 72 => {
          let k = field as i64;
          let was = uns[r1];
          regs[r3] = match regs[r1] {
            Some(a) => Some(sum_op(insn == 71, a, k)?),
            None => None,
          };
          uns[r3] = was && regs[r3].is_some_and(|v| v >= 0);
          pc += 1;
        }
        9 => pc = target,
        10 | 11 => {
          if regs[r1].is_none() == (insn == 10) {
            pc = target;
          } else {
            pc += 1;
          }
        }
        12..=17 => {
          let (a, b) = match (regs[r1], regs[r2]) {
            (Some(a), Some(b)) => (a, b),
            _ => return Err("878".to_string()),
          };
          if holds(insn - 12, a, b) {
            pc = target;
          } else {
            pc += 1;
          }
        }
        // 22 passes the row as 18 does, and ends its fragment.
        18 | 22 => return Ok((None, writes)),
        19 => return Ok((Some(field), Vec::new())),
        // 87 is 23 with a test of bits, whose number sets bit 15.
        23 | 27 | 87 => {
          let w2 = words[pc + 1];
          let column = row[(w2 >> 16) as usize];
          let (value, len) = if insn != 27 {
            let len = (w2 & 0xFFFF) as usize;
            if len != 4 {
              return Err(format!("value of {} bytes", len));
            }
            (Some(words[pc + 2] as i32 as i64), 2 + len.div_ceil(4))
          } else {
            (row[(w2 & 0xFFFF) as usize], 2)
          };
          let cmp = (w >> 12) & 0xF;
          match (value, column) {
            (Some(v), Some(c)) => {
              if holds(cmp, v, c) {
                pc = target;
              } else {
                pc += len;
              }
            }
            _ => match (w >> 6) & 3 {
              2 => pc = target,
              3 => pc += len,
              rule => return Err(format!("NULL rule {}", rule)),
            },
          }
        }
        24 | 25 => {
          let column = row[(words[pc + 1] >> 16) as usize];
          if column.is_none() == (insn == 24) {
            pc = target;
          } else {
            pc += 2;
          }
        }
        28 | 29 | 32..=34 | 92 | 93 | 96..=98 => {
          let second = if insn >= 64 {
            Some(field as i64)
          } else {
            regs[r2]
          };
          let either = uns[r1] || (insn < 64 && uns[r2]);
          regs[r3] = match (regs[r1], second) {
            (Some(a), Some(b)) => Some(bit_op(insn & 63, a, b)?),
            _ => None,
          };
          uns[r3] = either;
          pc += 1;
        }
        30 | 31 | 35 | 94 | 95 | 99 => {
          let second = if insn >= 64 {
            Some(field as i64)
          } else {
            regs[r2]
          };
          let either = uns[r1] || (insn < 64 && uns[r2]);
          regs[r3] = match (regs[r1], second) {
            (Some(a), Some(b)) => Some(math_op(insn & 63, a, b)?),
            _ => None,
          };
          uns[r3] = either && regs[r3].is_some_and(|v| v >= 0);
          pc += 1;
        }
        36 => {
          regs[r3] = regs[r1].map(|a| !a);
          uns[r3] = uns[r1];
          pc += 1;
        }
        76..=81 => {
          let a = match regs[r1] {
            Some(a) => a,
            None => return Err("878".to_string()),
          };
          // The integer of bits 9 to 14, and an unsigned register
          // compared as one.
          let k = ((w >> 9) & 0x3F) as i64;
          let jumps = if uns[r1] && a < 0 {
            matches!(insn - 76, 1 | 4 | 5)
          } else {
            holds(insn - 76, a, k)
          };
          if jumps {
            pc = target;
          } else {
            pc += 1;
          }
        }
        49..=52 | 113..=116 => {
          // The place in the field and the value in R1, or the place
          // in R1 and the value in R2.
          let (at, dest) = if insn >= 64 {
            (regs[r1].ok_or("878")?, r2)
          } else {
            (field as i64, r1)
          };
          let bytes = 1usize << ((insn & 63) - 49);
          let place = place_of(at, bytes)?;
          let mut le = [0u8; 8];
          le[..bytes].copy_from_slice(&mem[place..place + bytes]);
          regs[dest] = Some(i64::from_le_bytes(le));
          uns[dest] = bytes < 8;
          pc += 1;
        }
        53..=56 | 117..=120 => {
          let (at, signed) = if insn >= 64 {
            (regs[r2].ok_or("878")?, (insn & 63) == 56)
          } else {
            (field as i64, insn == 56)
          };
          // 1, 2 and 4 bytes are of an unsigned register, 8 of a
          // signed one.
          let value = match regs[r1] {
            Some(value) if uns[r1] != signed => value,
            _ => return Err("878".to_string()),
          };
          let bytes = 1usize << ((insn & 63) - 53);
          let place = place_of(at, bytes)?;
          mem[place..place + bytes]
            .copy_from_slice(&value.to_le_bytes()[..bytes]);
          pc += 1;
        }
        62 => {
          let value = regs[r1].ok_or("878")?;
          let place = place_of(field as i64, 8)?;
          mem[place..place + 8].copy_from_slice(&value.to_le_bytes());
          pc += 1;
        }
        59 => {
          let size = field as usize;
          let place = place_of(regs[r1].ok_or("878")?, size.div_ceil(4) * 4)?;
          let mut i: usize = 0;
          while i < size {
            let word = words[pc + 1 + i / 4].to_ne_bytes();
            mem[place + i] = word[i % 4];
            i += 1;
          }
          regs[r2] = Some(size as i64);
          uns[r2] = false;
          pc += 1 + size.div_ceil(4);
        }
        60 => {
          let place = place_of(regs[r1].ok_or("878")?, 2)?;
          let size = mem[place] as i64 + 256 * mem[place + 1] as i64;
          regs[r2] = Some(size);
          uns[r2] = false;
          pc += 1;
        }
        124 => {
          let at = regs[r1].ok_or("878")?;
          let size = regs[r2].ok_or("878")?;
          let place = place_of(at, 2)?;
          if size <= 0 || size >= 32_632 {
            return Err("875".to_string());
          }
          mem[place] = size as u8;
          mem[place + 1] = (size >> 8) as u8;
          pc += 1;
        }
        125 => {
          let at = regs[r1].ok_or("878")?;
          let size = regs[r2].ok_or("878")?;
          if size < 0 {
            return Err("877".to_string());
          }
          let place = place_of(at, size as usize)?;
          mem[place..place + size as usize].fill(0);
          pc += 1;
        }
        121 => {
          regs[r1] = Some(inputs[field as usize]);
          uns[r1] = false;
          pc += 1;
        }
        // The model's row is always there: an update.
        61 => {
          regs[r1] = Some(IC_OP_TYPE_UPDATE);
          uns[r1] = false;
          pc += 1;
        }
        // An output takes any value but NULL; the model keeps none.
        123 => {
          if regs[r1].is_none() || field >= 16 {
            return Err("878".to_string());
          }
          pc += 1;
        }
        _ => return Err(format!("instruction {}", insn)),
      }
    }
  }

  /// The place `at` in memory, for `bytes` bytes; a place that is none
  /// is the data node's error.
  fn place_of(at: i64, bytes: usize) -> Result<usize, String> {
    if at < 0 || at as usize + bytes > 65_536 {
      return Err("877".to_string());
    }
    Ok(at as usize)
  }

  /// Bitwise instruction `insn` of `a` and `b`, both signed: a shift
  /// right keeps the sign, and a shift by more than 63 bits is the
  /// data node's error.
  fn bit_op(insn: u32, a: i64, b: i64) -> Result<i64, String> {
    if (insn == 28 || insn == 29) && !(0..=63).contains(&b) {
      return Err("891".to_string());
    }
    Ok(match insn {
      28 => ((a as u64) << b) as i64,
      29 => a >> b,
      32 => a & b,
      33 => a | b,
      _ => a ^ b,
    })
  }

  /// `a + b`, or `a − b`: one that does not fit 64 bits is the data
  /// node's error.
  fn sum_op(add: bool, a: i64, b: i64) -> Result<i64, String> {
    let result = if add {
      a.checked_add(b)
    } else {
      a.checked_sub(b)
    };
    result.ok_or_else(|| "854".to_string())
  }

  /// Instruction of arithmetic `insn` of `a` and `b`, both signed: a
  /// divisor of 0 and a result beyond 64 bits are the data node's
  /// errors.
  fn math_op(insn: u32, a: i64, b: i64) -> Result<i64, String> {
    if insn != 30 && b == 0 {
      return Err("887".to_string());
    }
    let result = match insn {
      30 => a.checked_mul(b),
      31 => a.checked_div(b),
      _ => a.checked_rem(b),
    };
    result.ok_or_else(|| "854".to_string())
  }

  /// Comparison `cmp`, 0 to 5, of `a` with `b`.
  fn holds(cmp: u32, a: i64, b: i64) -> bool {
    match cmp {
      0 => a == b,
      1 => a != b,
      2 => a < b,
      3 => a <= b,
      4 => a > b,
      5 => a >= b,
      // The bits of a mask, `a`, in a column, `b`.
      8 => b & a == a,
      9 => b & a != a,
      10 => b & a == 0,
      _ => b & a != 0,
    }
  }

  /// What SQL makes of a value, worked out from the tree.
  fn value_of(
    b: &ProgramBuilder,
    v: Value,
    row: &Row,
    inputs: &[i64; 16],
  ) -> Option<i64> {
    match &b.values[v.0 as usize] {
      ValueNode::Column(c) => row[*c as usize],
      ValueNode::Constant { column, bytes } => match bytes {
        Some(bytes) => {
          let attr = b.table.field(*column).expect("column");
          if is_bits(attr) {
            // The tests' BIT column is of one word.
            let mut word = [0u8; 4];
            word.copy_from_slice(&bytes[..4]);
            return Some(i64::from(u32::from_le_bytes(word)));
          }
          Some(integer_of(attr, bytes).expect("integer"))
        }
        None => None,
      },
      ValueNode::Integer(k) => Some(*k),
      ValueNode::Input(n) => Some(inputs[*n as usize]),
      ValueNode::Add(x, y) => {
        Some(value_of(b, *x, row, inputs)? + value_of(b, *y, row, inputs)?)
      }
      ValueNode::Subtract(x, y) => {
        Some(value_of(b, *x, row, inputs)? - value_of(b, *y, row, inputs)?)
      }
      ValueNode::Bits(op, x, y) => {
        let x = value_of(b, *x, row, inputs)?;
        let y = value_of(b, *y, row, inputs)?;
        Some(bit_op(*op as u32, x, y).expect("a count of bits"))
      }
      ValueNode::Math(op, x, y) => {
        let x = value_of(b, *x, row, inputs)?;
        let y = value_of(b, *y, row, inputs)?;
        Some(math_op(*op as u32, x, y).expect("a result"))
      }
      ValueNode::BitNot(x) => Some(!value_of(b, *x, row, inputs)?),
      // The model's row is always there.
      ValueNode::OpType => Some(IC_OP_TYPE_UPDATE),
    }
  }

  /// What SQL makes of a condition: true, false or unknown.
  fn truth_of(
    b: &ProgramBuilder,
    c: Cond,
    row: &Row,
    inputs: &[i64; 16],
  ) -> Option<bool> {
    match b.conds[c.0 as usize] {
      CondNode::Compare(cmp, x, y) => {
        let x = value_of(b, x, row, inputs)?;
        let y = value_of(b, y, row, inputs)?;
        let index = match cmp {
          Cmp::Eq => 0,
          Cmp::Ne => 1,
          Cmp::Lt => 2,
          Cmp::Le => 3,
          Cmp::Gt => 4,
          Cmp::Ge => 5,
        };
        Some(holds(index, x, y))
      }
      CondNode::Like(..) => panic!("the model has no characters"),
      CondNode::BitTest(..) => panic!("the model's rows have no bits"),
      CondNode::IsNull(v) => Some(value_of(b, v, row, inputs).is_none()),
      CondNode::IsNotNull(v) => Some(value_of(b, v, row, inputs).is_some()),
      CondNode::And(x, y) => {
        match (truth_of(b, x, row, inputs), truth_of(b, y, row, inputs)) {
          (Some(false), _) | (_, Some(false)) => Some(false),
          (Some(true), Some(true)) => Some(true),
          _ => None,
        }
      }
      CondNode::Or(x, y) => {
        match (truth_of(b, x, row, inputs), truth_of(b, y, row, inputs)) {
          (Some(true), _) | (_, Some(true)) => Some(true),
          (Some(false), Some(false)) => Some(false),
          _ => None,
        }
      }
      CondNode::Not(x) => truth_of(b, x, row, inputs).map(|t| !t),
    }
  }

  /// A small generator of trees, the same ones every run.
  struct Gen {
    state: u64,
  }

  impl Gen {
    fn below(&mut self, n: u32) -> u32 {
      self.state ^= self.state << 13;
      self.state ^= self.state >> 7;
      self.state ^= self.state << 17;
      ((self.state >> 32) as u32) % n
    }

    fn value(&mut self, f: &mut Fixture, depth: u32) -> Value {
      let columns = [ID, VAL, N, W];
      match self.below(if depth > 1 { 4 } else { 6 }) {
        0 | 1 => f.b.column(columns[self.below(4) as usize]),
        2 => {
          let k = self.below(5) as i32 - 2;
          if self.below(4) == 0 {
            f.null(VAL)
          } else {
            f.int(columns[self.below(4) as usize], k)
          }
        }
        3 => {
          if self.below(2) == 0 {
            f.b.integer(self.below(5) as i64 - 2)
          } else {
            f.b.input(self.below(3))
          }
        }
        4 => {
          let x = self.value(f, depth + 1);
          let y = self.value(f, depth + 1);
          f.b.add(x, y)
        }
        _ => {
          let x = self.value(f, depth + 1);
          let y = self.value(f, depth + 1);
          f.b.subtract(x, y)
        }
      }
    }

    fn cond(&mut self, f: &mut Fixture, depth: u32) -> Cond {
      let cmps = [Cmp::Eq, Cmp::Ne, Cmp::Lt, Cmp::Le, Cmp::Gt, Cmp::Ge];
      match self.below(if depth > 3 { 3 } else { 6 }) {
        0 => {
          let cmp = cmps[self.below(6) as usize];
          let x = self.value(f, 0);
          let y = self.value(f, 0);
          f.b.compare(cmp, x, y)
        }
        1 => {
          let x = self.value(f, 0);
          if self.below(2) == 0 {
            f.b.is_null(x)
          } else {
            f.b.is_not_null(x)
          }
        }
        2 => {
          let x = self.cond(f, depth + 1);
          f.b.not(x)
        }
        3 | 4 => {
          let x = self.cond(f, depth + 1);
          let y = self.cond(f, depth + 1);
          f.b.and(x, y)
        }
        _ => {
          let x = self.cond(f, depth + 1);
          let y = self.cond(f, depth + 1);
          f.b.or(x, y)
        }
      }
    }
  }

  #[test]
  fn compiled_programs_do_what_sqls_logic_says() {
    let domain: [Option<i64>; 4] = [None, Some(-1), Some(0), Some(2)];
    let mut rows: Vec<Row> = Vec::new();
    for id in [-1, 0, 2] {
      for val in domain {
        for n in [-1, 0, 2] {
          for w in domain {
            let mut row: Row = [None; 7];
            row[ID as usize] = Some(id);
            row[VAL as usize] = val;
            row[N as usize] = Some(n);
            row[W as usize] = w;
            rows.push(row);
          }
        }
      }
    }
    let mut g = Gen {
      state: 0x9E37_79B9_7F4A_7C15,
    };
    let mut compiled: u32 = 0;
    let mut round: u32 = 0;
    while round < 600 {
      round += 1;
      let mut f = Fixture::new();
      let top = g.cond(&mut f, 0);
      // An assignment to w, sometimes with a condition of its own.
      let assign = g.below(3);
      let mut condition: Option<Cond> = None;
      let mut value: Option<Value> = None;
      if assign > 0 {
        let column = f.b.column(VAL);
        let k = f.b.integer(g.below(70_000) as i64 - 35_000);
        let sum = f.b.add(column, k);
        value = Some(sum);
        if assign == 2 {
          let c = g.cond(&mut f, 2);
          condition = Some(c);
          f.b.assign_if(W, sum, c);
        } else {
          f.b.assign(W, sum);
        }
      }
      let program = match f.b.finish(Some(top)) {
        Ok(program) => program,
        Err(e) if e.code == err::IC_ERROR_CONDITION_TOO_COMPLEX => continue,
        Err(e) => panic!("round {}: error {}", round, e.code),
      };
      compiled += 1;
      let mut inputs = [0i64; 16];
      inputs[0] = g.below(5) as i64 - 2;
      inputs[1] = g.below(5) as i64 - 2;
      inputs[2] = g.below(5) as i64 - 2;
      for row in &rows {
        let (accepted, writes) = run(program.words(), row, &inputs)
          .unwrap_or_else(|e| panic!("round {}: {}", round, e));
        let expected = truth_of(&f.b, top, row, &inputs) == Some(true);
        assert_eq!(accepted, expected, "round {}, row {:?}", round, row);
        let mut expected_writes: Writes = Vec::new();
        if let (true, Some(sum)) = (expected, value) {
          let holds = match condition {
            Some(c) => truth_of(&f.b, c, row, &inputs) == Some(true),
            None => true,
          };
          if holds {
            expected_writes.push((W, value_of(&f.b, sum, row, &inputs)));
          }
        }
        assert_eq!(writes, expected_writes, "round {}, row {:?}", round, row);
      }
    }
    // Most trees fit the registers.
    assert!(compiled > 500, "{} compiled", compiled);
  }
}

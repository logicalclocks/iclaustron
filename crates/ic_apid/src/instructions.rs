// Copyright (c) 2026 Hopsworks and/or its affiliates.
// Licensed under the MIT License. See LICENSE in the repository root.

//! Programs written an instruction at a time, with registers, labels
//! and jumps either way, for what a condition and its assignments
//! cannot say: a loop (doc/rust/04-api-design.md, "Instructions"). New:
//! the C had nothing of the kind.
//!
//! **Beside the [`ProgramBuilder`](crate::program::ProgramBuilder), not
//! under it.** That one is told what must hold and what to assign, and
//! lays the instructions out itself. An [`InstructionBuilder`] is told
//! the instructions, in the order they run: what goes into which of the
//! eight registers, where the labels stand and which instruction jumps
//! to which. Both make a [`Program`], which an operation runs the same
//! way whichever made it.
//!
//! **Registers** hold integers of 64 bits, or NULL, and hold nothing a
//! program can count on before it has put something there. Integer
//! columns are read into them, and columns of 32 and 64 bits written
//! from them, on an update. A comparison of a NULL register fails the
//! program (878): a program tests one that may be NULL first. Sums and
//! the bitwise instructions give NULL where a register they take is
//! NULL. A value read from an unsigned column is unsigned, which a
//! shift right goes by: it fills with zeros, where a signed value keeps
//! its sign.
//!
//! **Labels and jumps.** A label is made, used by any number of jumps,
//! and placed once, before the instruction it names, before or after
//! the jumps to it. It is good in the builder that made it, and
//! another's is refused. A jump to a label placed before it goes
//! backwards, which makes a loop. The data node ends a program that
//! runs too long on a row (886): it counts about 16 000 instructions,
//! some for more than one. So a loop that does not end fails its
//! operation, or ends its scan, and nothing else.
//!
//! **Endings.** `accept` lets the row pass. `refuse` refuses it as a
//! missed condition is refused: a scan skips the row, and a key
//! operation fails with 7500 where it aborts on error and with 626
//! where it ignores errors. `refuse_with` refuses it with a code of the
//! application's own, 6000 to 6999, whatever the abort option; a scan
//! would end on one, so it does not take a program that has any. The
//! last instruction is an ending or a jump, so that no row runs off
//! the end.
//!
//! What is wrong is kept as the builder's error until the finish, as
//! the other builder keeps it.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use ic_port::err;
use ic_port::IcError;
use ic_signals::interp;
use ic_signals::interp::BitOp;
use ic_signals::interp::ColumnCmp;
use ic_signals::interp::Label as Place;
use ic_signals::interp::MathOp;
use ic_signals::interp::MemWidth;
use ic_signals::interp::NullRule;
use ic_signals::interp::ProgramWriter;
use ic_signals::table_props;

use crate::dict_cache::TableDef;
use crate::program;
use crate::program::BitTest;
use crate::program::Cmp;
use crate::program::Program;
use crate::program::ProgramParts;
use crate::record::Record;

/// The builders made so far; the next one's identity is one more, so
/// no two builders of a process share one.
static IC_BUILDERS_MADE: AtomicU64 = AtomicU64::new(0);

/// The marks a builder may have: 16 bits, without 0, which no label
/// has, and without the last, which with the last label would be the
/// C API's `IC_PROGRAM_NONE`.
const IC_BUILDER_MARKS: u64 = 0xFFFE;
/// The labels a builder hands out at most; a program has fewer words
/// than twice this.
const IC_MAX_LABELS: usize = 0x1_0000;

/// A place in a program that jumps go to, handed out by its builder
/// before it is placed, and good in that builder only: it carries its
/// builder's identity, which no other builder of the process has, so
/// that one from another builder is refused where it is used and not
/// taken for a label of this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label {
  /// The builder it is of; 0 for one named by its number alone.
  owner: u64,
  /// Its builder's mark above its number in the builder.
  code: u32,
}

impl Label {
  /// The label a number names, as the C API passes one. A number has
  /// room for its builder's 16-bit mark only, which builders share
  /// once 65,534 were made between them: such a label is known for
  /// another builder's by its mark, and not past that.
  pub fn from_u32(number: u32) -> Label {
    Label {
      owner: 0,
      code: number,
    }
  }

  /// The label's number: its builder's mark above its number in the
  /// builder.
  pub fn as_u32(self) -> u32 {
    self.code
  }
}

/// How many bytes of memory go to or from a register, and how they
/// are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryWidth {
  /// One byte, unsigned.
  U8,
  /// Two bytes, unsigned, the low one first.
  U16,
  /// Four bytes, unsigned.
  U32,
  /// Eight bytes, signed.
  I64,
}

impl MemoryWidth {
  fn mem_width(self) -> MemWidth {
    match self {
      MemoryWidth::U8 => MemWidth::U8,
      MemoryWidth::U16 => MemWidth::U16,
      MemoryWidth::U32 => MemWidth::U32,
      MemoryWidth::I64 => MemWidth::I64,
    }
  }
}

/// The bytes of memory a program has, numbered from 0.
pub const IC_PROGRAM_MEMORY: u32 = interp::IC_MAX_MEMORY + 1;

/// The registers a program has, numbered from 0.
pub const IC_PROGRAM_REGISTERS: u32 = interp::IC_INTERP_REGISTERS;

/// A program over a table, written an instruction at a time.
#[derive(Debug)]
pub struct InstructionBuilder {
  table: Arc<TableDef>,
  w: ProgramWriter,
  /// Where the `REFUSE` words of [`refuse`](Self::refuse) are.
  refusals: Vec<u32>,
  /// Its identity, from 1, which its labels carry.
  id: u64,
  /// The mark the numbers of its labels carry, 1 to
  /// [`IC_BUILDER_MARKS`]: its identity as far as 16 bits hold it.
  mark: u32,
  /// The labels a jump goes to, a flag each.
  used: Vec<bool>,
  inputs: u32,
  writes: bool,
  own_codes: bool,
  /// It ends a fragment at a row.
  stops: bool,
  /// The outputs it writes, a bit each.
  outputs: u32,
  uses_disk: bool,
  /// The last instruction ends the program or jumps away.
  ended: bool,
  error: Option<IcError>,
}

impl InstructionBuilder {
  /// A builder of a program for `table`'s rows.
  pub fn new(table: &Arc<TableDef>) -> InstructionBuilder {
    let mut w = ProgramWriter::new();
    w.allow_backward();
    let made = IC_BUILDERS_MADE.fetch_add(1, Ordering::Relaxed);
    InstructionBuilder {
      table: Arc::clone(table),
      w,
      refusals: Vec::new(),
      id: made + 1,
      mark: 1 + (made % IC_BUILDER_MARKS) as u32,
      used: Vec::new(),
      inputs: 0,
      writes: false,
      own_codes: false,
      stops: false,
      outputs: 0,
      uses_disk: false,
      ended: false,
      error: None,
    }
  }

  /// The table the program is for.
  pub fn table(&self) -> &Arc<TableDef> {
    &self.table
  }

  /// A new label, to be placed once and jumped to from anywhere in
  /// this builder's program. One of another builder is refused where it
  /// is used (`IC_ERROR_BAD_PROGRAM`).
  pub fn label(&mut self) -> Label {
    let number = self.used.len();
    if number >= IC_MAX_LABELS {
      self.fail(err::IC_ERROR_CONDITION_TOO_COMPLEX);
      return Label::from_u32(0);
    }
    self.used.push(false);
    self.w.new_label();
    Label {
      owner: self.id,
      code: (self.mark << 16) | number as u32,
    }
  }

  /// Place `label` before the next instruction.
  pub fn place(&mut self, label: Label) {
    let place = match self.place_for(label) {
      Some(place) if self.w.place_of(place).is_none() => place,
      _ => {
        self.fail(err::IC_ERROR_BAD_PROGRAM);
        return;
      }
    };
    self.w.place(place);
    // An instruction is to follow: a jump here must find one.
    self.ended = false;
  }

  /// R`reg` = the row's value of `column`, an integer column; NULL if
  /// the column is.
  pub fn read_column(&mut self, reg: u32, column: u32) {
    if !self.check_reg(reg) || !self.check_column(column, false) {
      return;
    }
    self.w.read_column(reg, column);
    self.ended = false;
  }

  /// `column` = R`reg`, cut to the column's size; NULL if the register
  /// is. An integer column of 32 or 64 bits, and only on an update.
  pub fn write_column(&mut self, column: u32, reg: u32) {
    if !self.check_reg(reg) || !self.check_column(column, true) {
      return;
    }
    self.w.write_column(column, reg);
    self.writes = true;
    self.ended = false;
  }

  /// R`reg` = NULL.
  pub fn set_null(&mut self, reg: u32) {
    if !self.check_reg(reg) {
      return;
    }
    self.w.set_null(reg);
    self.ended = false;
  }

  /// R`reg` = `value`.
  pub fn set_integer(&mut self, reg: u32, value: i64) {
    if !self.check_reg(reg) {
      return;
    }
    if (0..=0xFFFF).contains(&value) {
      self.w.set_16(reg, value as u16);
    } else if (0..=u32::MAX as i64).contains(&value) {
      self.w.set_32(reg, value as u32);
    } else {
      self.w.set_64(reg, value as u64);
    }
    self.ended = false;
  }

  /// R`reg` = input `input`, 0 to 15, which each operation sets.
  pub fn read_input(&mut self, reg: u32, input: u32) {
    if !self.check_reg(reg) {
      return;
    }
    if input >= program::IC_PROGRAM_INPUTS {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.w.read_input(reg, input);
    self.inputs |= 1 << input;
    self.ended = false;
  }

  /// R`reg` = the type of the operation the program runs for, never
  /// NULL: `IC_OP_TYPE_INSERT` for a write whose row is new, which the
  /// program sees only where the write asks for it
  /// (`WriteKeyArgs::program_on_insert`), and `IC_OP_TYPE_UPDATE` for a
  /// write or an update whose row was there.
  pub fn load_op_type(&mut self, reg: u32) {
    if !self.check_reg(reg) {
      return;
    }
    self.w.load_op_type(reg);
    self.ended = false;
  }

  /// Output `output`, 0 to 15, = R`reg`, which must hold a value: a
  /// NULL fails the program (878). The operation reads back every
  /// output the program has an instruction for, so each must be written
  /// on every way through it that accepts: one left unwritten fails the
  /// operation (946).
  pub fn write_output(&mut self, output: u32, reg: u32) {
    if !self.check_reg(reg) {
      return;
    }
    if output >= program::IC_PROGRAM_OUTPUTS {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.w.write_output(output, reg);
    self.outputs |= 1 << output;
    self.ended = false;
  }

  /// R`dest` = R`a` + R`b`; NULL if either is.
  pub fn add(&mut self, dest: u32, a: u32, b: u32) {
    if !self.check_reg(dest) || !self.check_reg(a) || !self.check_reg(b) {
      return;
    }
    self.w.add(dest, a, b);
    self.ended = false;
  }

  /// R`dest` = R`a` − R`b`; NULL if either is.
  pub fn subtract(&mut self, dest: u32, a: u32, b: u32) {
    if !self.check_reg(dest) || !self.check_reg(a) || !self.check_reg(b) {
      return;
    }
    self.w.subtract(dest, a, b);
    self.ended = false;
  }

  /// R`dest` = R`src` + `value`, in one instruction; NULL if R`src`
  /// is.
  pub fn add_integer(&mut self, dest: u32, src: u32, value: u16) {
    if !self.check_reg(dest) || !self.check_reg(src) {
      return;
    }
    self.w.add_imm(dest, src, value);
    self.ended = false;
  }

  /// R`dest` = R`src` − `value`, in one instruction; NULL if R`src`
  /// is.
  pub fn subtract_integer(&mut self, dest: u32, src: u32, value: u16) {
    if !self.check_reg(dest) || !self.check_reg(src) {
      return;
    }
    self.w.subtract_imm(dest, src, value);
    self.ended = false;
  }

  /// R`dest` = R`src`, NULL too, and unsigned if it is.
  pub fn copy(&mut self, dest: u32, src: u32) {
    self.add_integer(dest, src, 0);
  }

  /// R`dest` = R`a` × R`b`; NULL if either is. A product that does
  /// not fit 64 bits fails the program (854).
  pub fn multiply(&mut self, dest: u32, a: u32, b: u32) {
    self.math(MathOp::Multiply, dest, a, b);
  }

  /// R`dest` = R`src` × `value`, in one instruction; NULL if R`src`
  /// is.
  pub fn multiply_integer(&mut self, dest: u32, src: u32, value: u16) {
    self.math_integer(MathOp::Multiply, dest, src, value);
  }

  /// R`dest` = R`a` ÷ R`b`, what is over dropped; NULL if either is.
  /// A divisor of 0 fails the program (887).
  pub fn divide(&mut self, dest: u32, a: u32, b: u32) {
    self.math(MathOp::Divide, dest, a, b);
  }

  /// R`dest` = R`src` ÷ `value`, in one instruction; NULL if R`src`
  /// is. `value` is not 0.
  pub fn divide_integer(&mut self, dest: u32, src: u32, value: u16) {
    self.math_integer(MathOp::Divide, dest, src, value);
  }

  /// R`dest` = what is over of R`a` ÷ R`b`, with R`a`'s sign; NULL if
  /// either is. A divisor of 0 fails the program (887).
  pub fn remainder(&mut self, dest: u32, a: u32, b: u32) {
    self.math(MathOp::Remainder, dest, a, b);
  }

  /// R`dest` = what is over of R`src` ÷ `value`, in one instruction;
  /// NULL if R`src` is. `value` is not 0.
  pub fn remainder_integer(&mut self, dest: u32, src: u32, value: u16) {
    self.math_integer(MathOp::Remainder, dest, src, value);
  }

  fn math(&mut self, op: MathOp, dest: u32, a: u32, b: u32) {
    if !self.check_reg(dest) || !self.check_reg(a) || !self.check_reg(b) {
      return;
    }
    self.w.math(op, dest, a, b);
    self.ended = false;
  }

  fn math_integer(&mut self, op: MathOp, dest: u32, src: u32, value: u16) {
    if !self.check_reg(dest) || !self.check_reg(src) {
      return;
    }
    if op.divides() && value == 0 {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.w.math_imm(op, dest, src, value);
    self.ended = false;
  }

  /// R`dest` = R`a` AND R`b`, bit by bit; NULL if either is.
  pub fn bit_and(&mut self, dest: u32, a: u32, b: u32) {
    self.bits(BitOp::And, dest, a, b);
  }

  /// R`dest` = R`src` AND `value`, bit by bit, in one instruction;
  /// NULL if R`src` is.
  pub fn bit_and_integer(&mut self, dest: u32, src: u32, value: u16) {
    self.bits_integer(BitOp::And, dest, src, value);
  }

  /// R`dest` = R`a` OR R`b`, bit by bit; NULL if either is.
  pub fn bit_or(&mut self, dest: u32, a: u32, b: u32) {
    self.bits(BitOp::Or, dest, a, b);
  }

  /// R`dest` = R`src` OR `value`, bit by bit, in one instruction;
  /// NULL if R`src` is.
  pub fn bit_or_integer(&mut self, dest: u32, src: u32, value: u16) {
    self.bits_integer(BitOp::Or, dest, src, value);
  }

  /// R`dest` = R`a` XOR R`b`, bit by bit; NULL if either is.
  pub fn bit_xor(&mut self, dest: u32, a: u32, b: u32) {
    self.bits(BitOp::Xor, dest, a, b);
  }

  /// R`dest` = R`src` XOR `value`, bit by bit, in one instruction;
  /// NULL if R`src` is.
  pub fn bit_xor_integer(&mut self, dest: u32, src: u32, value: u16) {
    self.bits_integer(BitOp::Xor, dest, src, value);
  }

  /// R`dest` = R`src` with every bit inverted; NULL if R`src` is.
  pub fn bit_not(&mut self, dest: u32, src: u32) {
    if !self.check_reg(dest) || !self.check_reg(src) {
      return;
    }
    self.w.bit_not(dest, src);
    self.ended = false;
  }

  /// R`dest` = R`a` shifted left by R`count` bits; NULL if either is.
  /// A count that is not 0 to 63 fails the program (891).
  pub fn shift_left(&mut self, dest: u32, a: u32, count: u32) {
    self.bits(BitOp::ShiftLeft, dest, a, count);
  }

  /// R`dest` = R`src` shifted left by `count` bits, 0 to 63, in one
  /// instruction; NULL if R`src` is.
  pub fn shift_left_integer(&mut self, dest: u32, src: u32, count: u32) {
    self.shift_integer(BitOp::ShiftLeft, dest, src, count);
  }

  /// R`dest` = R`a` shifted right by R`count` bits; NULL if either is.
  /// A signed value keeps its sign, and one read from an unsigned
  /// column is filled with zeros. A count that is not 0 to 63 fails the
  /// program (891).
  pub fn shift_right(&mut self, dest: u32, a: u32, count: u32) {
    self.bits(BitOp::ShiftRight, dest, a, count);
  }

  /// R`dest` = R`src` shifted right by `count` bits, 0 to 63, in one
  /// instruction; NULL if R`src` is.
  pub fn shift_right_integer(&mut self, dest: u32, src: u32, count: u32) {
    self.shift_integer(BitOp::ShiftRight, dest, src, count);
  }

  fn bits(&mut self, op: BitOp, dest: u32, a: u32, b: u32) {
    if !self.check_reg(dest) || !self.check_reg(a) || !self.check_reg(b) {
      return;
    }
    self.w.bits(op, dest, a, b);
    self.ended = false;
  }

  fn bits_integer(&mut self, op: BitOp, dest: u32, src: u32, value: u16) {
    if !self.check_reg(dest) || !self.check_reg(src) {
      return;
    }
    self.w.bits_imm(op, dest, src, value);
    self.ended = false;
  }

  fn shift_integer(&mut self, op: BitOp, dest: u32, src: u32, count: u32) {
    if count > interp::IC_MAX_SHIFT {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.bits_integer(op, dest, src, count as u16);
  }

  /// Jump to `to`.
  pub fn jump(&mut self, to: Label) {
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.jump(to);
    self.ended = true;
  }

  /// Jump to `to` if R`a` compares with R`b` as `cmp` says, else go
  /// on. Both must hold values: a NULL fails the program (878).
  pub fn jump_if(&mut self, cmp: Cmp, a: u32, b: u32, to: Label) {
    if !self.check_reg(a) || !self.check_reg(b) {
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.jump_if(cmp.reg_cmp(), a, b, to);
    self.ended = false;
  }

  /// Jump to `to` if R`reg` compares with `value`, 0 to 63, as `cmp`
  /// says, in one instruction; else go on. A NULL register fails the
  /// program (878).
  pub fn jump_if_integer(&mut self, cmp: Cmp, reg: u32, value: u32, to: Label) {
    if !self.check_reg(reg) {
      return;
    }
    if value > interp::IC_MAX_JUMP_IMM {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.jump_if_imm(cmp.reg_cmp(), reg, value, to);
    self.ended = false;
  }

  /// Jump to `to` if R`reg` is NULL, else go on.
  pub fn jump_if_null(&mut self, reg: u32, to: Label) {
    if !self.check_reg(reg) {
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.jump_if_null(reg, to);
    self.ended = false;
  }

  /// Jump to `to` if `column`, one of characters or of bytes, matches
  /// `pattern` as SQL's LIKE has it, else go on; a NULL column goes
  /// on. In the pattern `%` stands for any characters, `_` for one,
  /// and `\` before either for itself; it is in the column's
  /// character set and is not empty.
  pub fn jump_if_like(&mut self, column: u32, pattern: &[u8], to: Label) {
    self.like(ColumnCmp::Like, column, pattern, to);
  }

  /// Jump to `to` if `column` does not match `pattern`, else go on; a
  /// NULL column goes on, as one that matches does.
  pub fn jump_if_not_like(&mut self, column: u32, pattern: &[u8], to: Label) {
    self.like(ColumnCmp::NotLike, column, pattern, to);
  }

  fn like(&mut self, cmp: ColumnCmp, column: u32, pattern: &[u8], to: Label) {
    let on_disk = match self.table.field(column) {
      Some(attr) if program::is_matched(attr) => {
        attr.storage_kind == table_props::IC_STORAGE_DISK
      }
      Some(_) => {
        self.fail(err::IC_ERROR_NOT_SUPPORTED);
        return;
      }
      None => {
        self.fail(err::IC_ERROR_NO_SUCH_FIELD);
        return;
      }
    };
    // A value of no bytes is a NULL to the data node.
    if pattern.is_empty() {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.uses_disk |= on_disk;
    self
      .w
      .test_column_value(cmp, NullRule::GoOn, column, pattern, to);
    self.ended = false;
  }

  /// Jump to `to` if `column`, of any type, compares as `cmp` says
  /// with its value in `row`, a row laid out by `rec`, a record over
  /// the builder's table; else go on, as a NULL column does. The value
  /// is copied now. Characters compare by the column's collation. A
  /// NULL in the row is refused at the finish (`IC_ERROR_BAD_PROGRAM`):
  /// [`jump_if_column_null`](Self::jump_if_column_null) tests for one.
  pub fn jump_if_column(
    &mut self,
    cmp: Cmp,
    column: u32,
    rec: &Record,
    row: &[u8],
    to: Label,
  ) {
    if !self.check_any_column(column) {
      return;
    }
    let bytes = match program::constant_of(&self.table, rec, row, column) {
      // A value of no bytes is a NULL to the data node.
      Ok(Some(bytes)) if !bytes.is_empty() => bytes,
      Ok(_) => {
        self.fail(err::IC_ERROR_BAD_PROGRAM);
        return;
      }
      Err(e) => {
        self.fail(e.code);
        return;
      }
    };
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    // The value stands first in a column test.
    let cmp = cmp.swapped().column_cmp();
    self
      .w
      .test_column_value(cmp, NullRule::GoOn, column, &bytes, to);
    self.ended = false;
  }

  /// Jump to `to` if the bits of `column`, a BIT column, are against
  /// a mask as `test` says: all, not all, none or any of the mask's
  /// bits set in the column. The mask is the column's value in `row`,
  /// a row laid out by `rec`, a record over the builder's table, copied
  /// now. A NULL column goes on. A column that is no BIT column
  /// (`IC_ERROR_NOT_SUPPORTED`) and a NULL in the row
  /// (`IC_ERROR_BAD_PROGRAM`) are refused at the finish.
  pub fn jump_if_bits(
    &mut self,
    test: BitTest,
    column: u32,
    rec: &Record,
    row: &[u8],
    to: Label,
  ) {
    if !self.check_any_column(column) {
      return;
    }
    let mask = match self.table.field(column) {
      Some(attr) if program::is_bits(attr) => {
        match program::constant_of(&self.table, rec, row, column) {
          Ok(Some(bytes)) if !bytes.is_empty() => {
            Ok(program::mask_of(attr, &bytes))
          }
          Ok(_) => Err(err::IC_ERROR_BAD_PROGRAM),
          Err(e) => Err(e.code),
        }
      }
      _ => Err(err::IC_ERROR_NOT_SUPPORTED),
    };
    let mask = match mask {
      Ok(mask) => mask,
      Err(code) => {
        self.fail(code);
        return;
      }
    };
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.test_column_value(
      test.column_cmp(),
      NullRule::GoOn,
      column,
      &mask,
      to,
    );
    self.ended = false;
  }

  /// Jump to `to` if column `a` compares with column `b` as `cmp`
  /// says, else go on, as it does where either is NULL. The two are of
  /// one type, length, precision, scale and collation, or the finish
  /// refuses (`IC_ERROR_NOT_COMPARABLE`).
  pub fn jump_if_columns(&mut self, cmp: Cmp, a: u32, b: u32, to: Label) {
    if !self.check_any_column(a) || !self.check_any_column(b) {
      return;
    }
    let same = match (self.table.field(a), self.table.field(b)) {
      (Some(x), Some(y)) => program::is_same_type(x, y),
      _ => false,
    };
    if !same {
      self.fail(err::IC_ERROR_NOT_COMPARABLE);
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    // The other column stands first, as a value does.
    let cmp = cmp.swapped().column_cmp();
    self.w.test_column_column(cmp, NullRule::GoOn, a, b, to);
    self.ended = false;
  }

  /// Jump to `to` if `column`, of any type, is NULL, else go on.
  pub fn jump_if_column_null(&mut self, column: u32, to: Label) {
    if !self.check_any_column(column) {
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.jump_if_column_null(column, to);
    self.ended = false;
  }

  /// Jump to `to` if `column`, of any type, holds a value, else go on.
  pub fn jump_if_column_value(&mut self, column: u32, to: Label) {
    if !self.check_any_column(column) {
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.jump_if_column_value(column, to);
    self.ended = false;
  }

  /// Jump to `to` if R`reg` holds a value, else go on.
  pub fn jump_if_value(&mut self, reg: u32, to: Label) {
    if !self.check_reg(reg) {
      return;
    }
    let to = match self.check_jump(to) {
      Some(to) => to,
      None => return,
    };
    self.w.jump_if_value(reg, to);
    self.ended = false;
  }

  /// End: the row passes, and an update's columns are written.
  pub fn accept(&mut self) {
    self.w.accept();
    self.ended = true;
  }

  /// End: the row passes and is the last of its fragment, which the
  /// scan reads no further; the scan's other fragments go on, each to
  /// a last row of its own. A key operation takes it as `accept`. A
  /// continuous scan does not take a program that has one
  /// (`IC_ERROR_NOT_SUPPORTED`): RonDB 26.10 aborts the data node on it.
  pub fn accept_last(&mut self) {
    self.w.accept_last();
    self.stops = true;
    self.ended = true;
  }

  /// End: the row is refused as a missed condition is. A scan passes
  /// it over; a key operation fails with 7500 where it aborts on error
  /// and with 626 where it ignores errors.
  pub fn refuse(&mut self) {
    self.refusals.push(self.w.len() as u32);
    self.w.refuse(interp::IC_REFUSE_NO_ROW);
    self.ended = true;
  }

  /// End: the row is refused with `code`, a code of the application's
  /// own, 6000 to 6999, whatever the operation's abort option. Key
  /// operations only: a scan does not take a program that has one.
  pub fn refuse_with(&mut self, code: u32) {
    if code < u32::from(interp::IC_REFUSE_OWN_FIRST)
      || code > u32::from(interp::IC_REFUSE_OWN_LAST)
    {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return;
    }
    self.w.refuse(code as u16);
    self.own_codes = true;
    self.ended = true;
  }

  /// The program, once every label a jump goes to is placed and the
  /// last instruction is an ending or a jump. The first error met in
  /// writing it comes back here.
  pub fn finish(&mut self) -> Result<Arc<Program>, IcError> {
    if let Some(e) = self.error {
      return Err(e);
    }
    if !self.ended {
      return Err(IcError::new(err::IC_ERROR_BAD_PROGRAM));
    }
    let mut label: u32 = 0;
    while (label as usize) < self.used.len() {
      let placed = self.w.place_of(Place::from_u32(label)).is_some();
      if self.used[label as usize] && !placed {
        return Err(IcError::new(err::IC_ERROR_BAD_PROGRAM));
      }
      label += 1;
    }
    // The length first: a program too long may also have a jump too
    // far, and is to be called too long.
    if self.w.len() > program::IC_MAX_PROGRAM_WORDS {
      return Err(IcError::new(err::IC_ERROR_CONDITION_TOO_COMPLEX));
    }
    self.w.finish()?;
    Ok(Arc::new(Program::from_parts(ProgramParts {
      table: Arc::clone(&self.table),
      code: self.w.words().to_vec(),
      refusals: self.refusals.clone(),
      inputs: self.inputs,
      writes: self.writes,
      own_codes: self.own_codes,
      stops: self.stops,
      outputs: self.outputs,
      uses_disk: self.uses_disk,
    })))
  }

  /// `column`, whole, into memory at R`at`; R`size` = its bytes, NULL
  /// for a NULL column. The bytes are the column's as the data node
  /// keeps them, its one or two length bytes first where it has them,
  /// and they stand 4 bytes after R`at`: the 4 before them are the
  /// data node's. R`at` is a multiple of 4.
  pub fn read_column_to_memory(&mut self, column: u32, at: u32, size: u32) {
    if !self.check_reg(at) || !self.check_reg(size) {
      return;
    }
    if !self.check_any_column(column) {
      return;
    }
    self.w.read_column_to_memory(column, at, size);
    self.ended = false;
  }

  /// R`count` bytes of `column`, from its byte R`from` on, into memory
  /// 4 bytes after R`at`; R`size` = the bytes read, fewer where the
  /// column ends before, and NULL for a NULL column and where R`from`
  /// is past the column's end. The column's length bytes are its first
  /// bytes. R`count` is 1 or more, and the column one of bytes or of
  /// characters, not an integer (875 otherwise).
  ///
  /// RonDB 26.10.1 reads a column with length bytes from its first
  /// byte whatever R`from` says, while R`size` is as it should be: only
  /// a column of a fixed size gives the part asked for.
  pub fn read_column_part(
    &mut self,
    column: u32,
    at: u32,
    from: u32,
    count: u32,
    size: u32,
  ) {
    if !self.check_reg(at) || !self.check_reg(from) {
      return;
    }
    if !self.check_reg(count) || !self.check_reg(size) {
      return;
    }
    if column > interp::IC_MAX_PART_COLUMN {
      self.fail(err::IC_ERROR_NOT_SUPPORTED);
      return;
    }
    if !self.check_any_column(column) {
      return;
    }
    self.w.read_column_part(column, at, from, count, size);
    self.ended = false;
  }

  /// R`dest` = the bytes of memory at `offset`, as `width` says: 1, 2
  /// or 4 bytes give an unsigned value, 8 a signed one.
  pub fn load(&mut self, width: MemoryWidth, dest: u32, offset: u16) {
    if !self.check_reg(dest) {
      return;
    }
    self.w.load(width.mem_width(), dest, offset);
    self.ended = false;
  }

  /// R`dest` = the bytes of memory at R`at`, as `width` says.
  pub fn load_at(&mut self, width: MemoryWidth, dest: u32, at: u32) {
    if !self.check_reg(dest) || !self.check_reg(at) {
      return;
    }
    self.w.load_at(width.mem_width(), dest, at);
    self.ended = false;
  }

  /// Memory at `offset` = R`src`, as many bytes as `width` says. 1, 2
  /// and 4 bytes are of an unsigned register and 8 of a signed one:
  /// another kind, and a NULL, fail the program (878).
  pub fn store(&mut self, width: MemoryWidth, offset: u16, src: u32) {
    if !self.check_reg(src) {
      return;
    }
    self.w.store(width.mem_width(), offset, src);
    self.ended = false;
  }

  /// Memory at R`at` = R`src`, as [`store`](Self::store) has it.
  pub fn store_at(&mut self, width: MemoryWidth, at: u32, src: u32) {
    if !self.check_reg(src) || !self.check_reg(at) {
      return;
    }
    self.w.store_at(width.mem_width(), at, src);
    self.ended = false;
  }

  /// The 8 bytes of memory at `offset` = R`src`, signed or unsigned; a
  /// NULL fails the program (878).
  pub fn store_register(&mut self, offset: u16, src: u32) {
    if !self.check_reg(src) {
      return;
    }
    self.w.store_register(offset, src);
    self.ended = false;
  }

  /// `bytes` into memory at R`at`; R`size` = their number. 1 to 32 632
  /// bytes, which go in the program.
  pub fn copy_to_memory(&mut self, at: u32, size: u32, bytes: &[u8]) {
    if !self.check_reg(at) || !self.check_reg(size) {
      return;
    }
    let most = interp::IC_MAX_MEMORY_COPY as usize;
    if bytes.is_empty() || bytes.len() > most {
      self.fail(err::IC_ERROR_VALUE_TOO_LONG);
      return;
    }
    self.w.copy_to_memory(at, size, bytes);
    self.ended = false;
  }

  /// R`size` bytes of memory at R`at` = 0.
  pub fn zero_memory(&mut self, at: u32, size: u32) {
    if !self.check_reg(at) || !self.check_reg(size) {
      return;
    }
    self.w.zero_memory(at, size);
    self.ended = false;
  }

  /// R`dest` = the two bytes of memory at R`at` as a length, the low
  /// one first: what a column of two length bytes starts with.
  pub fn load_size(&mut self, dest: u32, at: u32) {
    if !self.check_reg(dest) || !self.check_reg(at) {
      return;
    }
    self.w.load_size(dest, at);
    self.ended = false;
  }

  /// The two bytes of memory at R`at` = R`size` as a length, 1 or
  /// more, whatever the register's kind.
  pub fn store_size(&mut self, at: u32, size: u32) {
    if !self.check_reg(at) || !self.check_reg(size) {
      return;
    }
    self.w.store_size(at, size);
    self.ended = false;
  }

  /// `column` = R`size` bytes of memory, which stand 4 bytes after
  /// R`at` and are the column's as the data node keeps them, the
  /// length bytes first where it has them. The 4 bytes at R`at` are
  /// the data node's, and written over. A size of 0 makes the column
  /// NULL. R`at` is a multiple of 4. On an update only.
  pub fn write_column_from_memory(&mut self, column: u32, at: u32, size: u32) {
    if !self.check_memory_write(column, at, size) {
      return;
    }
    self.w.write_column_from_memory(column, at, size);
    self.writes = true;
    self.ended = false;
  }

  /// R`size` bytes of memory, 8 bytes after R`at`, appended to
  /// `column`, one with length bytes: the bytes are length bytes as
  /// the column's and then what is appended, and R`size` counts both.
  /// The 8 bytes at R`at` are the data node's. On an update only. A
  /// NULL column is not appended to (829), nor nothing (843), nor a
  /// column of a fixed size (841).
  ///
  /// **What is appended must fit the column.** RonDB 26.10.1 takes an
  /// append that makes the column longer than it may be, and the data
  /// node that next reads the row stops, at a restart too. The
  /// program is to see that it fits: the column's length is in its
  /// length bytes ([`read_column_to_memory`](Self::read_column_to_memory)).
  pub fn append_column_from_memory(&mut self, column: u32, at: u32, size: u32) {
    if !self.check_memory_write(column, at, size) {
      return;
    }
    self.w.append_column_from_memory(column, at, size);
    self.writes = true;
    self.ended = false;
  }

  /// R`size` bytes of memory, 8 bytes after R`at` and with no length
  /// bytes of their own, written into `column` from its byte R`from`
  /// on, the column's length bytes counted in R`from`; the column
  /// grows to hold them, to its size at most (842). One with length
  /// bytes (841), on an update only. The 8 bytes at R`at` are the data
  /// node's.
  ///
  /// **The column must not be NULL.** RonDB 26.10.1 stops its data
  /// nodes at the commit of such a write. The program is to test for
  /// it first, and write the column whole where it is
  /// ([`write_column_from_memory`](Self::write_column_from_memory)).
  pub fn write_column_part(
    &mut self,
    column: u32,
    at: u32,
    size: u32,
    from: u32,
  ) {
    if !self.check_reg(from) || !self.check_memory_write(column, at, size) {
      return;
    }
    self.w.write_column_part(column, at, size, from);
    self.writes = true;
    self.ended = false;
  }

  /// The registers and the column of a write from memory.
  fn check_memory_write(&mut self, column: u32, at: u32, size: u32) -> bool {
    self.check_reg(at) && self.check_reg(size) && self.check_any_column(column)
  }

  /// A column the table has, of any kind.
  fn check_any_column(&mut self, column: u32) -> bool {
    match self.table.field(column) {
      Some(attr) => {
        self.uses_disk |= attr.storage_kind == table_props::IC_STORAGE_DISK;
        true
      }
      None => {
        self.fail(err::IC_ERROR_NO_SUCH_FIELD);
        false
      }
    }
  }

  /// The writer's label behind `label`, if it is this builder's: its
  /// builder is this one, or it names none and its mark is ours, and
  /// its number is one handed out.
  fn place_for(&self, label: Label) -> Option<Place> {
    let number = label.code & 0xFFFF;
    let ours = label.owner == self.id || label.owner == 0;
    if !ours
      || label.code >> 16 != self.mark
      || number as usize >= self.used.len()
    {
      return None;
    }
    Some(Place::from_u32(number))
  }

  /// A register there is.
  fn check_reg(&mut self, reg: u32) -> bool {
    if reg >= IC_PROGRAM_REGISTERS {
      self.fail(err::IC_ERROR_BAD_PROGRAM);
      return false;
    }
    true
  }

  /// An integer column of the table, of 32 or 64 bits where it is
  /// written.
  fn check_column(&mut self, column: u32, written: bool) -> bool {
    let (fits, on_disk) = match self.table.field(column) {
      Some(attr) => (
        if written {
          program::is_wide_integer(attr)
        } else {
          program::is_integer(attr)
        },
        attr.storage_kind == table_props::IC_STORAGE_DISK,
      ),
      None => {
        self.fail(err::IC_ERROR_NO_SUCH_FIELD);
        return false;
      }
    };
    if !fits {
      self.fail(err::IC_ERROR_NOT_SUPPORTED);
      return false;
    }
    self.uses_disk |= on_disk;
    true
  }

  /// The writer's label for a jump to `to`: a label of this builder,
  /// and not one placed at the jump itself.
  fn check_jump(&mut self, to: Label) -> Option<Place> {
    let place = match self.place_for(to) {
      Some(place) if self.w.place_of(place) != Some(self.w.len() as u32) => {
        place
      }
      _ => {
        self.fail(err::IC_ERROR_BAD_PROGRAM);
        return None;
      }
    };
    self.used[(to.code & 0xFFFF) as usize] = true;
    Some(place)
  }

  /// Keep the first error.
  fn fail(&mut self, code: i32) {
    if self.error.is_none() {
      self.error = Some(IcError::new(code));
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::program::check_program;
  use crate::program::run_model_code;
  use crate::program::test_table;
  use crate::program::test_table_with_disk;

  // The tests' table (program.rs): id INT, val INT NULL, name VARCHAR,
  // code CHAR, big BIGINT UNSIGNED NULL, n INT, w INT NULL.
  const VAL: u32 = 1;
  const NAME: u32 = 2;
  const BIG: u32 = 4;
  const N: u32 = 5;
  const W: u32 = 6;
  const FLAGS: u32 = 7;

  /// w = val × n by adding val n times, refusing a row whose val is
  /// NULL and, with 6001, one whose n is negative.
  fn times() -> InstructionBuilder {
    let mut b = InstructionBuilder::new(&test_table());
    let again = b.label();
    let done = b.label();
    let no_value = b.label();
    let negative = b.label();
    b.read_column(0, VAL);
    b.jump_if_null(0, no_value);
    b.read_column(1, N);
    b.set_integer(2, 0);
    b.set_integer(3, 0);
    b.jump_if(Cmp::Lt, 1, 3, negative);
    b.place(again);
    b.jump_if(Cmp::Ge, 3, 1, done);
    b.add(2, 2, 0);
    b.add_integer(3, 3, 1);
    b.jump(again);
    b.place(done);
    b.write_column(W, 2);
    b.accept();
    b.place(no_value);
    b.refuse();
    b.place(negative);
    b.refuse_with(6001);
    b
  }

  #[test]
  fn a_loop_jumps_backwards_to_a_label_placed_before() {
    let p = times().finish().expect("finish");
    assert_eq!(
      p.words(),
      [
        0x0001_0001,          // r0 = val
        0x000B_000A,          // if r0 is NULL, 11 on, to the refusal
        0x0005_0041,          // r1 = n
        0x0000_0084,          // r2 = 0
        0x0000_00C4,          // r3 = 0
        0x0008_064E,          // if r1 < r3, 8 on, to the code
        0x0004_02D1,          // if r3 >= r1, 4 on, to the write
        0x0002_0087,          // r2 = r2 + r0
        0x0001_30C7 | 0x8000, // r3 = r3 + 1, instruction 71
        0x8003_0009,          // 3 back, to the comparison
        0x0006_0082,          // w = r2
        0x0000_0012,          // accept
        0x0272_0013,          // refuse, 626 until the operation says
        0x1771_0013,          // refuse with 6001
      ]
    );
    assert!(p.writes());
    assert!(p.own_codes());
    assert!(!p.uses_disk());
    assert_eq!(p.inputs(), 0);
    // The plain refusal takes the operation's code, the other keeps
    // its own.
    let mut out: Vec<u32> = Vec::new();
    p.code_into(interp::IC_REFUSE_CONDITION, &mut out);
    assert_eq!(out[12], 0x1d4c_0013);
    assert_eq!(out[13], 0x1771_0013);
  }

  #[test]
  fn the_loop_runs_on_the_model() {
    let p = times().finish().expect("finish");
    let inputs = [0i64; 16];
    let row = |val: Option<i64>, n: i64| {
      [Some(1), val, None, None, None, Some(n), None]
    };
    let (refused, writes) =
      run_model_code(p.words(), &row(Some(7), 6), &inputs).expect("ran");
    assert_eq!(refused, None);
    assert_eq!(writes, [(W, Some(42))]);
    let (refused, writes) =
      run_model_code(p.words(), &row(Some(7), 0), &inputs).expect("ran");
    assert_eq!(refused, None);
    assert_eq!(writes, [(W, Some(0))]);
    let (refused, _) =
      run_model_code(p.words(), &row(None, 6), &inputs).expect("ran");
    assert_eq!(refused, Some(626));
    let (refused, _) =
      run_model_code(p.words(), &row(Some(7), -1), &inputs).expect("ran");
    assert_eq!(refused, Some(6001));
    // Six instructions before the loop, four each turn and three
    // after: 3997 turns are within the 16 000 the model runs, and one
    // more is not. The data node counts some instructions for more: it
    // was seen to run 3996 turns and not 3997 (chapter 05 §9.4).
    assert!(run_model_code(p.words(), &row(Some(1), 3997), &inputs).is_ok());
    let e = run_model_code(p.words(), &row(Some(1), 3998), &inputs)
      .expect_err("long");
    assert_eq!(e, "886");
  }

  /// w = the bits set in val, counted in a loop: the lowest bit added,
  /// val shifted right by one, until nothing is left. A NULL val is
  /// refused, and so is a negative one, whose sign would never shift
  /// out.
  fn count_bits() -> InstructionBuilder {
    let mut b = InstructionBuilder::new(&test_table());
    let again = b.label();
    let done = b.label();
    let no = b.label();
    b.read_column(0, VAL);
    b.jump_if_null(0, no);
    b.set_integer(1, 0);
    b.set_integer(2, 0);
    b.jump_if(Cmp::Lt, 0, 1, no);
    b.place(again);
    b.jump_if(Cmp::Eq, 0, 1, done);
    b.bit_and_integer(3, 0, 1);
    b.add(2, 2, 3);
    b.shift_right_integer(0, 0, 1);
    b.jump(again);
    b.place(done);
    b.write_column(W, 2);
    b.accept();
    b.place(no);
    b.refuse();
    b
  }

  #[test]
  fn bits_are_counted_by_a_loop_of_and_and_shift() {
    let p = count_bits().finish().expect("finish");
    assert_eq!(p.words()[6], 0x0001_8000 | 32 | (3 << 12));
    assert_eq!(p.words()[8], 0x0001_8000 | 29);
    let inputs = [0i64; 16];
    for (val, bits) in [
      (0i64, 0i64),
      (1, 1),
      (0b1011_0110, 5),
      (i32::MAX as i64, 31),
    ] {
      let row = [Some(1), Some(val), None, None, None, Some(0), None];
      let (refused, writes) =
        run_model_code(p.words(), &row, &inputs).expect("ran");
      assert_eq!(refused, None, "{}", val);
      assert_eq!(writes, [(W, Some(bits))], "{}", val);
    }
    let row = [Some(1), Some(-4), None, None, None, Some(0), None];
    let (refused, _) = run_model_code(p.words(), &row, &inputs).expect("ran");
    assert_eq!(refused, Some(626));
  }

  #[test]
  fn each_bitwise_instruction_does_what_it_says_on_the_model() {
    // w = the instruction's result of val and n, or of val and 12.
    type Write = fn(&mut InstructionBuilder);
    let run = |write: Write, val: i64, n: i64| {
      let mut b = InstructionBuilder::new(&test_table());
      b.read_column(0, VAL);
      b.read_column(1, N);
      write(&mut b);
      b.write_column(W, 2);
      b.accept();
      let p = b.finish().expect("finish");
      let row = [Some(1), Some(val), None, None, None, Some(n), None];
      run_model_code(p.words(), &row, &[0i64; 16]).map(|(_, w)| w[0].1)
    };
    let val: i64 = 0b1100;
    let n: i64 = 0b1010;
    assert_eq!(run(|b| b.bit_and(2, 0, 1), val, n), Ok(Some(0b1000)));
    assert_eq!(run(|b| b.bit_or(2, 0, 1), val, n), Ok(Some(0b1110)));
    assert_eq!(run(|b| b.bit_xor(2, 0, 1), val, n), Ok(Some(0b0110)));
    assert_eq!(run(|b| b.bit_not(2, 0), val, n), Ok(Some(!0b1100)));
    assert_eq!(run(|b| b.shift_left(2, 0, 1), 3, 4), Ok(Some(48)));
    assert_eq!(run(|b| b.shift_right(2, 0, 1), 48, 4), Ok(Some(3)));
    // A signed value keeps its sign.
    assert_eq!(run(|b| b.shift_right(2, 0, 1), -48, 4), Ok(Some(-3)));
    assert_eq!(run(|b| b.bit_and_integer(2, 0, 12), 10, 0), Ok(Some(8)));
    assert_eq!(run(|b| b.bit_or_integer(2, 0, 12), 10, 0), Ok(Some(14)));
    assert_eq!(run(|b| b.bit_xor_integer(2, 0, 12), 10, 0), Ok(Some(6)));
    assert_eq!(
      run(|b| b.shift_left_integer(2, 0, 12), 1, 0),
      Ok(Some(4096))
    );
    assert_eq!(
      run(|b| b.shift_right_integer(2, 0, 12), 8192, 0),
      Ok(Some(2))
    );
    // A shift by 64 bits, or by a negative count, is the data node's
    // error; by an integer, the finish's.
    assert_eq!(
      run(|b| b.shift_left(2, 0, 1), 1, 64),
      Err("891".to_string())
    );
    assert_eq!(
      run(|b| b.shift_right(2, 0, 1), 1, -1),
      Err("891".to_string())
    );
    assert_eq!(
      refused(|b| {
        b.shift_left_integer(0, 0, 64);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
    assert_eq!(
      refused(|b| {
        b.bit_xor(0, 8, 0);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
  }

  #[test]
  fn each_instruction_of_arithmetic_does_what_it_says_on_the_model() {
    // w = the instruction's result of val and n, or of val and 7.
    type Write = fn(&mut InstructionBuilder);
    let run = |write: Write, val: i64, n: i64| {
      let mut b = InstructionBuilder::new(&test_table());
      b.read_column(0, VAL);
      b.read_column(1, N);
      write(&mut b);
      b.write_column(W, 2);
      b.accept();
      let p = b.finish().expect("finish");
      let row = [Some(1), Some(val), None, None, None, Some(n), None];
      run_model_code(p.words(), &row, &[0i64; 16]).map(|(_, w)| w[0].1)
    };
    assert_eq!(run(|b| b.multiply(2, 0, 1), 6, -7), Ok(Some(-42)));
    assert_eq!(run(|b| b.divide(2, 0, 1), 45, 7), Ok(Some(6)));
    assert_eq!(run(|b| b.remainder(2, 0, 1), 45, 7), Ok(Some(3)));
    // What is over is dropped, and has the sign of what is divided.
    assert_eq!(run(|b| b.divide(2, 0, 1), -45, 7), Ok(Some(-6)));
    assert_eq!(run(|b| b.remainder(2, 0, 1), -45, 7), Ok(Some(-3)));
    assert_eq!(run(|b| b.remainder(2, 0, 1), 45, -7), Ok(Some(3)));
    assert_eq!(run(|b| b.multiply_integer(2, 0, 7), 6, 0), Ok(Some(42)));
    assert_eq!(run(|b| b.divide_integer(2, 0, 7), 45, 0), Ok(Some(6)));
    assert_eq!(run(|b| b.remainder_integer(2, 0, 7), 45, 0), Ok(Some(3)));
    // A divisor of 0 and a result beyond 64 bits are the data node's
    // errors; a divisor of 0 in the instruction, the finish's.
    assert_eq!(run(|b| b.divide(2, 0, 1), 1, 0), Err("887".to_string()));
    assert_eq!(run(|b| b.remainder(2, 0, 1), 1, 0), Err("887".to_string()));
    assert_eq!(
      run(|b| b.multiply(2, 0, 1), i64::MAX, 2),
      Err("854".to_string())
    );
    assert_eq!(
      run(|b| b.divide(2, 0, 1), i64::MIN, -1),
      Err("854".to_string())
    );
    assert_eq!(
      refused(|b| {
        b.divide_integer(0, 0, 0);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
    assert_eq!(
      refused(|b| {
        b.remainder_integer(0, 0, 0);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
    assert_eq!(
      refused(|b| {
        b.multiply(0, 8, 0);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
  }

  /// A row of the default record with `value` in INT column `id`, or
  /// NULL there.
  fn int_row(rec: &Record, id: u32, value: Option<i32>) -> Vec<u8> {
    let mut row = vec![0u8; rec.row_size() as usize];
    let position = rec.position_of(id).expect("position");
    match value {
      Some(value) => {
        let at = rec.field(position).expect("field").offset() as usize;
        row[at..at + 4].copy_from_slice(&value.to_le_bytes());
      }
      None => rec.set_null(&mut row, position, true).expect("null"),
    }
    row
  }

  /// Whether `p` accepts a row whose val and w are these.
  fn accepts(p: &Program, val: Option<i64>, w: Option<i64>) -> bool {
    let row = [Some(1), val, None, None, None, Some(0), w];
    let (code, _) = run_model_code(p.words(), &row, &[0; 16]).expect("run");
    code.is_none()
  }

  #[test]
  fn the_operations_type_is_loaded_into_a_register() {
    let t = test_table();
    // Refuse anything but an update: the model's row is always there.
    let mut b = InstructionBuilder::new(&t);
    let passes = b.label();
    b.load_op_type(2);
    b.set_integer(3, program::IC_OP_TYPE_UPDATE);
    b.jump_if(Cmp::Eq, 2, 3, passes);
    b.refuse();
    b.place(passes);
    b.accept();
    let p = b.finish().expect("finish");
    assert_eq!(p.words()[0], (2 << 6) | 61);
    assert!(!p.writes());
    assert!(accepts(&p, Some(4), None));
    // A register that is none fails the finish, and the instruction
    // does not end a program.
    let mut b = InstructionBuilder::new(&t);
    b.load_op_type(8);
    b.accept();
    assert!(b.finish().is_err());
    let mut b = InstructionBuilder::new(&t);
    b.load_op_type(0);
    assert!(b.finish().is_err());
  }

  #[test]
  fn a_register_is_written_to_an_output() {
    let t = test_table();
    // Output 5 = val, output 0 = 9.
    let mut b = InstructionBuilder::new(&t);
    b.read_column(2, VAL);
    b.set_integer(3, 9);
    b.write_output(5, 2);
    b.write_output(0, 3);
    b.accept();
    let p = b.finish().expect("finish");
    let n = p.words().len();
    assert_eq!(
      p.words()[n - 3..],
      [
        (5 << 16) | 0x8000 | (2 << 6) | 59,
        0x8000 | (3 << 6) | 59,
        0x12
      ]
    );
    assert_eq!(p.outputs(), 0b10_0001);
    assert!(!p.writes());
    assert!(accepts(&p, Some(4), None));
    assert!(check_program(&p, &t, false, true).is_ok());
    assert!(check_program(&p, &t, false, false).is_ok());

    // An output or a register that is none fails the finish, and an
    // output does not end a program.
    let mut b = InstructionBuilder::new(&t);
    b.write_output(16, 0);
    b.accept();
    assert_eq!(
      b.finish().expect_err("no such output").code,
      err::IC_ERROR_BAD_PROGRAM
    );
    let mut b = InstructionBuilder::new(&t);
    b.write_output(0, 8);
    b.accept();
    assert!(b.finish().is_err());
    let mut b = InstructionBuilder::new(&t);
    b.set_integer(0, 1);
    b.write_output(0, 0);
    assert!(b.finish().is_err());
    let mut b = InstructionBuilder::new(&t);
    b.accept();
    assert_eq!(b.finish().expect("finish").outputs(), 0);
  }

  #[test]
  fn a_row_is_accepted_as_the_last_of_its_fragment() {
    let t = test_table();
    let rec = Record::default_for(&t, None).expect("record");
    let ten = int_row(&rec, VAL, Some(10));
    // A row whose val > 10 is its fragment's last; any other passes.
    let mut b = InstructionBuilder::new(&t);
    let last = b.label();
    b.jump_if_column(Cmp::Gt, VAL, &rec, &ten, last);
    b.accept();
    b.place(last);
    b.accept_last();
    let p = b.finish().expect("finish");
    assert_eq!(p.words()[3..], [0x12, 0x16]);
    assert!(accepts(&p, Some(11), None));
    assert!(accepts(&p, Some(3), None));
    assert!(!p.writes());
    assert!(!p.own_codes());
    assert!(p.stops());
    assert!(check_program(&p, &t, true, false).is_ok());
    assert!(check_program(&p, &t, false, false).is_ok());

    // It ends the program as the other ends do.
    let mut b = InstructionBuilder::new(&t);
    b.accept_last();
    assert_eq!(b.finish().expect("finish").words(), [0x16]);
    let mut b = InstructionBuilder::new(&t);
    b.accept();
    assert!(!b.finish().expect("finish").stops());
  }

  #[test]
  fn a_column_is_compared_with_a_value_and_with_a_column() {
    let t = test_table();
    let rec = Record::default_for(&t, None).expect("record");
    let ten = int_row(&rec, VAL, Some(10));
    // Accept where val > 10; a NULL val goes on, to the refusal.
    let mut b = InstructionBuilder::new(&t);
    let hit = b.label();
    b.jump_if_column(Cmp::Gt, VAL, &rec, &ten, hit);
    b.refuse();
    b.place(hit);
    b.accept();
    let p = b.finish().expect("finish");
    // The value stands first, so it is 10 < val; a NULL goes on.
    assert_eq!(
      p.words()[..3],
      [0x0004_20D7, (VAL << 16) | 4, 10] // on 4 words, the 4 bytes after
    );
    assert!(accepts(&p, Some(11), None));
    assert!(!accepts(&p, Some(10), None));
    assert!(!accepts(&p, Some(-3), None));
    assert!(!accepts(&p, None, None));
    assert!(!p.writes());
    assert!(check_program(&p, &t, false, false).is_ok());

    // Each comparison reads the column first.
    for (cmp, below, same, above) in [
      (Cmp::Eq, false, true, false),
      (Cmp::Ne, true, false, true),
      (Cmp::Lt, true, false, false),
      (Cmp::Le, true, true, false),
      (Cmp::Gt, false, false, true),
      (Cmp::Ge, false, true, true),
    ] {
      let mut b = InstructionBuilder::new(&t);
      let hit = b.label();
      b.jump_if_column(cmp, VAL, &rec, &ten, hit);
      b.refuse();
      b.place(hit);
      b.accept();
      let p = b.finish().expect("finish");
      assert_eq!(accepts(&p, Some(9), None), below, "{:?} below", cmp);
      assert_eq!(accepts(&p, Some(10), None), same, "{:?} same", cmp);
      assert_eq!(accepts(&p, Some(11), None), above, "{:?} above", cmp);
      // Two columns the same way: val against w.
      let mut b = InstructionBuilder::new(&t);
      let hit = b.label();
      b.jump_if_columns(cmp, VAL, W, hit);
      b.refuse();
      b.place(hit);
      b.accept();
      let p = b.finish().expect("finish");
      assert_eq!(p.words()[1], (VAL << 16) | W);
      assert_eq!(accepts(&p, Some(9), Some(10)), below, "{:?} below", cmp);
      assert_eq!(accepts(&p, Some(10), Some(10)), same, "{:?} same", cmp);
      assert_eq!(accepts(&p, Some(11), Some(10)), above, "{:?} above", cmp);
      // A NULL on either side goes on.
      assert!(!accepts(&p, None, Some(10)));
      assert!(!accepts(&p, Some(10), None));
    }

    // A loop that uses one: count n down from 3 while val is not 10,
    // which it never is here, and accept; a val of 10 is refused.
    let mut b = InstructionBuilder::new(&t);
    let again = b.label();
    let out = b.label();
    let bad = b.label();
    b.set_integer(0, 3);
    b.place(again);
    b.jump_if_column(Cmp::Eq, VAL, &rec, &ten, bad);
    b.jump_if_integer(Cmp::Eq, 0, 0, out);
    b.subtract_integer(0, 0, 1);
    b.jump(again);
    b.place(bad);
    b.refuse();
    b.place(out);
    b.accept();
    let p = b.finish().expect("finish");
    assert!(accepts(&p, Some(7), None));
    assert!(!accepts(&p, Some(10), None));
  }

  #[test]
  fn the_bits_of_a_column_are_tested_against_a_mask() {
    let t = test_table();
    let rec = Record::default_for(&t, None).expect("record");
    // A mask of 0x005 for flags, a BIT(12): what the row has past the
    // column's twelfth bit is put out.
    let mask = int_row(&rec, FLAGS, Some(0xF005));
    let takes = |p: &Program, flags: Option<i64>| {
      let row = [Some(1), None, None, None, None, Some(0), None, flags];
      let (code, _) = run_model_code(p.words(), &row, &[0; 16]).expect("run");
      code.is_none()
    };
    for (test, number, all, some, none) in [
      (BitTest::AllSet, 8, true, false, false),
      (BitTest::NotAllSet, 9, false, true, true),
      (BitTest::NoneSet, 10, false, false, true),
      (BitTest::AnySet, 11, true, true, false),
    ] {
      let mut b = InstructionBuilder::new(&t);
      let hit = b.label();
      b.jump_if_bits(test, FLAGS, &rec, &mask, hit);
      b.refuse();
      b.place(hit);
      b.accept();
      let p = b.finish().expect("finish");
      // The test's number sets bit 15; a NULL goes on.
      assert_eq!(p.words()[0], 0x0004_00D7 | (number << 12), "{:?}", test);
      assert_eq!(p.words()[1..3], [(FLAGS << 16) | 4, 0x005]);
      assert_eq!(takes(&p, Some(0xF0F)), all, "{:?}", test);
      assert_eq!(takes(&p, Some(0x804)), some, "{:?}", test);
      assert_eq!(takes(&p, Some(0xFF0)), none, "{:?}", test);
      assert!(!takes(&p, None), "{:?}", test);
      assert!(!p.writes());
      assert!(check_program(&p, &t, false, false).is_ok());
    }
    // What the finish refuses: a column that is no BIT column, none at
    // all, and a NULL for the mask.
    let null = int_row(&rec, FLAGS, None);
    let ten = int_row(&rec, VAL, Some(10));
    let finish = |column: u32, row: &[u8]| {
      let mut b = InstructionBuilder::new(&t);
      let to = b.label();
      b.jump_if_bits(BitTest::AnySet, column, &rec, row, to);
      b.accept();
      b.place(to);
      b.accept();
      b.finish().map(|_| ()).map_err(|e| e.code)
    };
    assert_eq!(finish(FLAGS, &mask), Ok(()));
    assert_eq!(finish(VAL, &ten), Err(err::IC_ERROR_NOT_SUPPORTED));
    assert_eq!(finish(99, &mask), Err(err::IC_ERROR_NO_SUCH_FIELD));
    assert_eq!(finish(FLAGS, &null), Err(err::IC_ERROR_BAD_PROGRAM));
  }

  #[test]
  fn a_column_of_any_type_is_tested_for_null() {
    let t = test_table();
    // Accept a NULL val, refuse a row whose w holds a value.
    let mut b = InstructionBuilder::new(&t);
    let null = b.label();
    let value = b.label();
    b.jump_if_column_value(W, value);
    b.jump_if_column_null(VAL, null);
    b.refuse_with(6005);
    b.place(null);
    b.accept();
    b.place(value);
    b.refuse();
    let p = b.finish().expect("finish");
    assert_eq!(p.words()[0] & 0xFFFF, 25);
    assert_eq!(p.words()[1], W << 16);
    assert_eq!(p.words()[2] & 0xFFFF, 24);
    assert_eq!(p.words()[3], VAL << 16);
    assert!(accepts(&p, None, None));
    assert!(!accepts(&p, None, Some(1)));
    let row = [Some(1), Some(2), None, None, None, Some(0), None];
    let (code, _) = run_model_code(p.words(), &row, &[0; 16]).expect("run");
    assert_eq!(code, Some(6005));
    // A column of characters is tested as an integer is.
    let mut b = InstructionBuilder::new(&t);
    let null = b.label();
    b.jump_if_column_null(NAME, null);
    b.accept();
    b.place(null);
    b.refuse();
    assert_eq!(b.finish().expect("finish").words()[1], NAME << 16);
    // One kept on disk makes the program use the disk.
    let disk = test_table_with_disk(W);
    let rec = Record::default_for(&disk, None).expect("record");
    let five = int_row(&rec, W, Some(5));
    for which in 0..4 {
      let mut b = InstructionBuilder::new(&disk);
      let to = b.label();
      match which {
        0 => b.jump_if_column_null(W, to),
        1 => b.jump_if_column_value(W, to),
        2 => b.jump_if_column(Cmp::Eq, W, &rec, &five, to),
        _ => b.jump_if_columns(Cmp::Eq, VAL, W, to),
      }
      b.accept();
      b.place(to);
      b.accept();
      assert!(b.finish().expect("finish").uses_disk(), "{}", which);
    }
  }

  #[test]
  fn a_column_test_is_refused_where_it_cannot_be_made() {
    let t = test_table();
    let rec = Record::default_for(&t, None).expect("record");
    let ten = int_row(&rec, VAL, Some(10));
    let null = int_row(&rec, VAL, None);
    let finish = |write: &dyn Fn(&mut InstructionBuilder, Label)| {
      let mut b = InstructionBuilder::new(&t);
      let to = b.label();
      write(&mut b, to);
      b.accept();
      b.place(to);
      b.accept();
      b.finish().map(|_| ()).map_err(|e| e.code)
    };
    // A NULL has nothing to compare with.
    assert_eq!(
      finish(&|b, to| b.jump_if_column(Cmp::Eq, VAL, &rec, &null, to)),
      Err(err::IC_ERROR_BAD_PROGRAM)
    );
    // No such column, in the table or in the record.
    assert_eq!(
      finish(&|b, to| b.jump_if_column(Cmp::Eq, 99, &rec, &ten, to)),
      Err(err::IC_ERROR_NO_SUCH_FIELD)
    );
    let only_id = Record::default_for(&t, Some(&[0])).expect("record");
    let key = vec![0u8; only_id.row_size() as usize];
    assert_eq!(
      finish(&|b, to| b.jump_if_column(Cmp::Eq, VAL, &only_id, &key, to)),
      Err(err::IC_ERROR_NO_SUCH_FIELD)
    );
    for column in [99, VAL] {
      assert_eq!(
        finish(&|b, to| b.jump_if_columns(Cmp::Eq, column, 99, to)),
        Err(err::IC_ERROR_NO_SUCH_FIELD)
      );
    }
    assert_eq!(
      finish(&|b, to| b.jump_if_column_null(99, to)),
      Err(err::IC_ERROR_NO_SUCH_FIELD)
    );
    assert_eq!(
      finish(&|b, to| b.jump_if_column_value(99, to)),
      Err(err::IC_ERROR_NO_SUCH_FIELD)
    );
    // Columns of two types are not compared: an INT and a BIGINT.
    assert_eq!(
      finish(&|b, to| b.jump_if_columns(Cmp::Lt, VAL, BIG, to)),
      Err(err::IC_ERROR_NOT_COMPARABLE)
    );
    assert_eq!(
      finish(&|b, to| b.jump_if_columns(Cmp::Lt, NAME, VAL, to)),
      Err(err::IC_ERROR_NOT_COMPARABLE)
    );
    // Another builder's label.
    let mut other = InstructionBuilder::new(&t);
    let theirs = other.label();
    let mut b = InstructionBuilder::new(&t);
    b.jump_if_column_null(VAL, theirs);
    b.accept();
    assert_eq!(
      b.finish().map(|_| ()).map_err(|e| e.code),
      Err(err::IC_ERROR_BAD_PROGRAM)
    );
  }

  #[test]
  fn a_like_is_a_column_test_that_goes_on_at_a_null() {
    // Accept a name like 'r1%', refuse one not like 'r_', and refuse
    // what is left, a NULL name or one like 'r_', with a code.
    let mut b = InstructionBuilder::new(&test_table());
    let hit = b.label();
    let miss = b.label();
    b.jump_if_like(NAME, b"r1%", hit);
    b.jump_if_not_like(NAME, b"r_", miss);
    b.refuse_with(6003);
    b.place(hit);
    b.accept();
    b.place(miss);
    b.refuse();
    let p = b.finish().expect("finish");
    assert_eq!(
      p.words()[..8],
      [
        0x0007_60D7, // if name LIKE the 3 bytes after, on 7 words
        0x0002_0003,
        0x0025_3172,
        0x0005_70D7, // if name NOT LIKE the 2 bytes after, on 5 words
        0x0002_0002,
        0x0000_5F72,
        0x1773_0013,
        0x12,
      ]
    );
    assert!(p.own_codes());
    assert!(!p.writes());
    assert!(!p.uses_disk());
    // A column on disk makes the program one that reads the disk.
    for (column, disk) in [(NAME, true), (VAL, false)] {
      let mut b = InstructionBuilder::new(&test_table_with_disk(column));
      let hit = b.label();
      b.jump_if_not_like(NAME, b"r1%", hit);
      b.refuse();
      b.place(hit);
      b.accept();
      let p = b.finish().expect("finish");
      assert_eq!(p.uses_disk(), disk);
    }
    // A column of integers, one the table has not, and no pattern.
    assert_eq!(
      refused(|b| {
        let to = b.label();
        b.jump_if_like(VAL, b"1%", to);
        b.place(to);
        b.accept();
      }),
      err::IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(
      refused(|b| {
        let to = b.label();
        b.jump_if_not_like(99, b"1%", to);
        b.place(to);
        b.accept();
      }),
      err::IC_ERROR_NO_SUCH_FIELD
    );
    assert_eq!(
      refused(|b| {
        let to = b.label();
        b.jump_if_like(NAME, b"", to);
        b.place(to);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
  }

  /// The instructions of `write`, then w = register 7, run on a row
  /// whose val and n are given: w, or the model's error.
  fn w_of(
    write: &dyn Fn(&mut InstructionBuilder),
    val: Option<i64>,
    n: i64,
  ) -> Result<Option<i64>, String> {
    let mut b = InstructionBuilder::new(&test_table());
    write(&mut b);
    b.write_column(W, 7);
    b.accept();
    let p = b.finish().expect("finish");
    let row = [Some(1), val, None, None, None, Some(n), None];
    run_model_code(p.words(), &row, &[0i64; 16]).map(|(_, w)| w[0].1)
  }

  #[test]
  fn a_register_is_copied_and_compared_with_a_small_integer() {
    // A copy is an addition of 0, in one word; a NULL stays one.
    let mut b = InstructionBuilder::new(&test_table());
    b.copy(3, 5);
    b.accept();
    let p = b.finish().expect("finish");
    assert_eq!(p.words()[0], 0x8000 | 7 | (5 << 6) | (3 << 12));
    let copied = |b: &mut InstructionBuilder| {
      b.read_column(0, VAL);
      b.copy(7, 0);
    };
    assert_eq!(w_of(&copied, Some(-9), 0), Ok(Some(-9)));
    assert_eq!(w_of(&copied, None, 0), Ok(None));

    // w = 1 where val compares with the integer, else 0.
    let compared = |cmp: Cmp, value: u32| {
      move |b: &mut InstructionBuilder| {
        let yes = b.label();
        let end = b.label();
        b.read_column(0, VAL);
        b.set_integer(7, 0);
        b.jump_if_integer(cmp, 0, value, yes);
        b.jump(end);
        b.place(yes);
        b.set_integer(7, 1);
        b.place(end);
      }
    };
    for (val, cmp, value, expect) in [
      (5i64, Cmp::Eq, 5u32, 1i64),
      (5, Cmp::Eq, 6, 0),
      (5, Cmp::Ne, 5, 0),
      (5, Cmp::Ne, 6, 1),
      (5, Cmp::Lt, 6, 1),
      (5, Cmp::Lt, 5, 0),
      (5, Cmp::Le, 5, 1),
      (5, Cmp::Le, 4, 0),
      (5, Cmp::Gt, 4, 1),
      (5, Cmp::Gt, 5, 0),
      (5, Cmp::Ge, 5, 1),
      (5, Cmp::Ge, 63, 0),
      (63, Cmp::Eq, 63, 1),
      (-2, Cmp::Lt, 0, 1),
      (-2, Cmp::Ge, 0, 0),
    ] {
      assert_eq!(
        w_of(&compared(cmp, value), Some(val), 0),
        Ok(Some(expect)),
        "{} {:?} {}",
        val,
        cmp,
        value
      );
    }
    assert_eq!(w_of(&compared(Cmp::Eq, 0), None, 0), Err("878".to_string()));
    // An integer above 63 has no place in the instruction.
    assert_eq!(
      refused(|b| {
        let to = b.label();
        b.jump_if_integer(Cmp::Eq, 0, 64, to);
        b.place(to);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
    assert_eq!(
      refused(|b| {
        let to = b.label();
        b.jump_if_integer(Cmp::Eq, 8, 1, to);
        b.place(to);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
  }

  #[test]
  fn memory_is_loaded_and_stored_on_the_model() {
    use MemoryWidth::{I64, U16, U32, U8};
    // Bytes of the program, and what each width finds of them.
    let loaded = |width: MemoryWidth, at: bool| {
      move |b: &mut InstructionBuilder| {
        b.set_integer(0, 16);
        b.copy_to_memory(0, 1, b"\xF1\xF2\xF3\xF4\xF5\xF6\xF7\xF8\xF9");
        if at {
          b.set_integer(2, 17);
          b.load_at(width, 7, 2);
        } else {
          b.load(width, 7, 16);
        }
      }
    };
    let whole = i64::from_le_bytes(*b"\xF1\xF2\xF3\xF4\xF5\xF6\xF7\xF8");
    let next = i64::from_le_bytes(*b"\xF2\xF3\xF4\xF5\xF6\xF7\xF8\xF9");
    assert_eq!(w_of(&loaded(U8, false), None, 0), Ok(Some(0xF1)));
    assert_eq!(w_of(&loaded(U16, false), None, 0), Ok(Some(0xF2F1)));
    assert_eq!(w_of(&loaded(U32, false), None, 0), Ok(Some(0xF4F3_F2F1)));
    assert_eq!(w_of(&loaded(I64, false), None, 0), Ok(Some(whole)));
    assert_eq!(w_of(&loaded(U8, true), None, 0), Ok(Some(0xF2)));
    assert_eq!(w_of(&loaded(U16, true), None, 0), Ok(Some(0xF3F2)));
    assert_eq!(w_of(&loaded(U32, true), None, 0), Ok(Some(0xF5F4_F3F2)));
    assert_eq!(w_of(&loaded(I64, true), None, 0), Ok(Some(next)));
    // The register that says how many bytes were copied.
    let counted = |b: &mut InstructionBuilder| {
      b.set_integer(0, 16);
      b.copy_to_memory(0, 7, b"hello");
    };
    assert_eq!(w_of(&counted, None, 0), Ok(Some(5)));

    // A register stored and loaded again: 1, 2 and 4 bytes of an
    // unsigned one, which a load gives, and 8 of a signed one.
    let stored = |width: MemoryWidth, at: bool| {
      move |b: &mut InstructionBuilder| {
        b.set_integer(0, 16);
        b.copy_to_memory(0, 1, b"\xF1\xF2\xF3\xF4");
        b.load(U32, 3, 16);
        b.set_integer(4, -5);
        let value = if width == I64 { 4 } else { 3 };
        if at {
          b.set_integer(5, 32);
          b.store_at(width, 5, value);
        } else {
          b.store(width, 32, value);
        }
        b.load(I64, 7, 32);
      }
    };
    for at in [false, true] {
      assert_eq!(w_of(&stored(U8, at), None, 0), Ok(Some(0xF1)));
      assert_eq!(w_of(&stored(U16, at), None, 0), Ok(Some(0xF2F1)));
      assert_eq!(w_of(&stored(U32, at), None, 0), Ok(Some(0xF4F3_F2F1)));
      assert_eq!(w_of(&stored(I64, at), None, 0), Ok(Some(-5)));
    }
    // The register's kind counts, and a NULL is not stored.
    let wrong = |case: u32| {
      move |b: &mut InstructionBuilder| {
        b.set_integer(0, 16);
        b.copy_to_memory(0, 1, b"\x07");
        b.set_integer(7, 0);
        match case {
          0 => {
            b.set_integer(1, 5);
            b.store(U8, 32, 1);
          }
          1 => {
            b.load(U8, 1, 16);
            b.store(I64, 32, 1);
          }
          2 => {
            b.set_null(1);
            b.store_register(32, 1);
          }
          3 => {
            b.set_null(1);
            b.load_at(U8, 7, 1);
          }
          _ => {
            b.set_integer(1, 5);
            b.set_integer(2, 32);
            b.store_at(U16, 2, 1);
          }
        }
      }
    };
    for case in 0..5 {
      assert_eq!(
        w_of(&wrong(case), None, 0),
        Err("878".to_string()),
        "case {}",
        case
      );
    }
    // Any register of 8 bytes; an integer made unsigned by a sum with
    // an unsigned 0 and stored as a byte; bytes zeroed; a length.
    let any = |b: &mut InstructionBuilder| {
      b.set_integer(1, -7);
      b.store_register(48, 1);
      b.load(I64, 7, 48);
    };
    assert_eq!(w_of(&any, None, 0), Ok(Some(-7)));
    let made = |b: &mut InstructionBuilder| {
      b.load(U8, 2, 16);
      b.set_integer(3, 200);
      b.add(3, 3, 2);
      b.store(U8, 17, 3);
      b.load(U16, 7, 16);
    };
    assert_eq!(w_of(&made, None, 0), Ok(Some(200 * 256)));
    let zeroed = |b: &mut InstructionBuilder| {
      b.set_integer(0, 16);
      b.copy_to_memory(0, 1, b"hello");
      b.set_integer(1, 2);
      b.zero_memory(0, 1);
      b.load(U32, 7, 16);
    };
    let hell = i64::from(u32::from_le_bytes(*b"hell"));
    assert_eq!(w_of(&zeroed, None, 0), Ok(Some(hell & !0xFFFF)));
    let sized = |size: i64| {
      move |b: &mut InstructionBuilder| {
        b.set_integer(0, 64);
        b.set_integer(1, size);
        b.store_size(0, 1);
        b.load_size(7, 0);
      }
    };
    assert_eq!(w_of(&sized(300), None, 0), Ok(Some(300)));
    assert_eq!(w_of(&sized(0), None, 0), Err("875".to_string()));
    // A place past the memory's end.
    let past = |b: &mut InstructionBuilder| {
      b.set_integer(0, 70_000);
      b.load_at(U8, 7, 0);
    };
    assert_eq!(w_of(&past, None, 0), Err("877".to_string()));
    let over = |b: &mut InstructionBuilder| {
      b.set_integer(0, 65_534);
      b.copy_to_memory(0, 7, b"hello");
    };
    assert_eq!(w_of(&over, None, 0), Err("877".to_string()));
  }

  #[test]
  fn a_column_goes_to_memory_and_memory_to_a_column() {
    // The words, which the model does not run: it has no bytes for a
    // column.
    let mut b = InstructionBuilder::new(&test_table());
    b.read_column_to_memory(NAME, 0, 1);
    b.read_column_part(NAME, 0, 1, 2, 3);
    b.accept();
    let p = b.finish().expect("finish");
    assert_eq!(
      p.words()[..2],
      [
        (NAME << 16) | 48 | (1 << 12),
        (NAME << 19) | (2 << 16) | 47 | (1 << 9) | (3 << 12),
      ]
    );
    assert!(!p.writes());
    assert!(!p.uses_disk());
    let mut b = InstructionBuilder::new(&test_table());
    b.write_column_from_memory(NAME, 0, 1);
    b.append_column_from_memory(NAME, 0, 1);
    b.write_column_part(NAME, 0, 1, 2);
    b.accept();
    let p = b.finish().expect("finish");
    assert_eq!(
      p.words()[..3],
      [
        (NAME << 16) | 57 | (1 << 9),
        (NAME << 16) | 58 | (1 << 9),
        (NAME << 16) | 0x8000 | 58 | (1 << 9) | (2 << 12),
      ]
    );
    // Each of the three makes the program one that writes, which a
    // scan and a read do not take.
    type Write = fn(&mut InstructionBuilder);
    let writes: [Write; 3] = [
      |b| b.write_column_from_memory(NAME, 0, 1),
      |b| b.append_column_from_memory(NAME, 0, 1),
      |b| b.write_column_part(NAME, 0, 1, 2),
    ];
    for write in writes {
      let mut b = InstructionBuilder::new(&test_table());
      write(&mut b);
      b.accept();
      let p = b.finish().expect("finish");
      assert!(p.writes());
      let t = test_table();
      assert!(check_program(&p, &t, true, false).is_ok());
      assert!(check_program(&p, &t, false, false).is_err());
      assert!(check_program(&p, &t, false, true).is_err());
    }
    // A column on disk, read or written, makes it one that reads the
    // disk.
    let on_disk: [Write; 3] = [
      |b| b.read_column_to_memory(NAME, 0, 1),
      |b| b.read_column_part(NAME, 0, 1, 2, 3),
      |b| b.write_column_from_memory(NAME, 0, 1),
    ];
    for touch in on_disk {
      let mut b = InstructionBuilder::new(&test_table_with_disk(NAME));
      touch(&mut b);
      b.accept();
      assert!(b.finish().expect("finish").uses_disk());
    }
    // A column the table has not, a ninth register, and no bytes.
    assert_eq!(
      refused(|b| {
        b.read_column_to_memory(99, 0, 1);
        b.accept();
      }),
      err::IC_ERROR_NO_SUCH_FIELD
    );
    assert_eq!(
      refused(|b| {
        b.append_column_from_memory(99, 0, 1);
        b.accept();
      }),
      err::IC_ERROR_NO_SUCH_FIELD
    );
    assert_eq!(
      refused(|b| {
        b.write_column_part(NAME, 0, 1, 8);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
    assert_eq!(
      refused(|b| {
        b.load(MemoryWidth::U8, 8, 0);
        b.accept();
      }),
      err::IC_ERROR_BAD_PROGRAM
    );
    assert_eq!(
      refused(|b| {
        b.copy_to_memory(0, 1, b"");
        b.accept();
      }),
      err::IC_ERROR_VALUE_TOO_LONG
    );
    assert_eq!(
      refused(|b| {
        b.copy_to_memory(0, 1, &[0u8; 32_633]);
        b.accept();
      }),
      err::IC_ERROR_VALUE_TOO_LONG
    );
  }

  #[test]
  fn inputs_and_the_disk_are_kept_for_the_operation() {
    let mut b = InstructionBuilder::new(&test_table_with_disk(VAL));
    let low = b.label();
    b.read_column(0, VAL);
    b.read_input(1, 3);
    b.read_input(2, 0);
    b.subtract(0, 0, 2);
    b.subtract_integer(0, 0, 5);
    b.jump_if(Cmp::Lt, 0, 1, low);
    b.accept();
    b.place(low);
    b.refuse();
    let p = b.finish().expect("finish");
    assert_eq!(p.inputs(), 0b1001);
    assert!(p.uses_disk());
    assert!(!p.writes());
    assert!(!p.own_codes());
    let t = test_table_with_disk(VAL);
    // A scan takes it, loop or not, and so does a read.
    assert!(check_program(&p, &t, false, true).is_ok());
    assert!(check_program(&p, &t, false, false).is_ok());
    let mut inputs = [0i64; 16];
    inputs[0] = 10;
    inputs[3] = 100;
    let row = |val: i64| [Some(1), Some(val), None, None, None, Some(0), None];
    let (refused, _) =
      run_model_code(p.words(), &row(115), &inputs).expect("ran");
    assert_eq!(refused, None);
    let (refused, _) =
      run_model_code(p.words(), &row(114), &inputs).expect("ran");
    assert_eq!(refused, Some(626));
  }

  #[test]
  fn a_program_of_its_own_codes_or_its_writes_is_kept_from_where_it_cannot_run()
  {
    let t = test_table();
    let p = times().finish().expect("finish");
    // It writes: only an update. It has a code of its own: no scan.
    assert!(check_program(&p, &t, true, false).is_ok());
    let e = check_program(&p, &t, false, false).expect_err("a read");
    assert_eq!(e.code, err::IC_ERROR_NOT_SUPPORTED);
    let mut b = InstructionBuilder::new(&t);
    b.refuse_with(6999);
    let p = b.finish().expect("finish");
    let e = check_program(&p, &t, false, true).expect_err("a scan");
    assert_eq!(e.code, err::IC_ERROR_NOT_SUPPORTED);
    assert!(check_program(&p, &t, false, false).is_ok());
  }

  /// The error the finish gives a program `write` wrote.
  fn refused(write: fn(&mut InstructionBuilder)) -> i32 {
    let mut b = InstructionBuilder::new(&test_table());
    write(&mut b);
    b.finish().expect_err("refused").code
  }

  #[test]
  fn what_is_wrong_is_refused_at_the_finish() {
    let bad = err::IC_ERROR_BAD_PROGRAM;
    // Nothing; no ending; an ending and then more; a label placed
    // last.
    assert_eq!(refused(|_| {}), bad);
    assert_eq!(refused(|b| b.set_integer(0, 1)), bad);
    assert_eq!(
      refused(|b| {
        b.accept();
        b.set_integer(0, 1);
      }),
      bad
    );
    assert_eq!(
      refused(|b| {
        let end = b.label();
        b.jump(end);
        b.accept();
        b.place(end);
      }),
      bad
    );
    // A ninth register, a seventeenth input.
    assert_eq!(
      refused(|b| {
        b.set_integer(8, 1);
        b.accept();
      }),
      bad
    );
    assert_eq!(
      refused(|b| {
        b.read_input(0, 16);
        b.accept();
      }),
      bad
    );
    // A label never placed, placed twice, not the builder's, and a
    // jump to itself.
    assert_eq!(
      refused(|b| {
        let never = b.label();
        b.jump_if_null(0, never);
        b.accept();
      }),
      bad
    );
    assert_eq!(
      refused(|b| {
        let twice = b.label();
        b.place(twice);
        b.accept();
        b.place(twice);
        b.accept();
      }),
      bad
    );
    assert_eq!(
      refused(|b| {
        b.jump(Label::from_u32(3));
        b.accept();
      }),
      bad
    );
    // Another builder's label, of the same number as one of ours, is
    // not taken for ours.
    let mut other = InstructionBuilder::new(&test_table());
    let theirs = other.label();
    let mut b = InstructionBuilder::new(&test_table());
    let ours = b.label();
    assert_eq!(theirs.as_u32() & 0xFFFF, ours.as_u32() & 0xFFFF);
    assert_ne!(theirs, ours);
    b.jump_if_null(0, theirs);
    b.accept();
    b.place(ours);
    b.refuse_with(6002);
    assert_eq!(b.finish().expect_err("another's label").code, bad);
    let mut b = InstructionBuilder::new(&test_table());
    let _ours = b.label();
    b.place(theirs);
    b.accept();
    assert_eq!(b.finish().expect_err("another's label placed").code, bad);
    // Nor is one of a builder that has our mark, as one made 65,534
    // builders after it has; by its number alone it is.
    let mut b = InstructionBuilder::new(&test_table());
    b.mark = other.mark;
    let ours = b.label();
    assert_eq!(theirs.as_u32(), ours.as_u32());
    assert_ne!(theirs, ours);
    b.jump(theirs);
    b.place(ours);
    b.accept();
    assert_eq!(b.finish().expect_err("a label of our mark").code, bad);
    let mut b = InstructionBuilder::new(&test_table());
    b.mark = other.mark;
    let ours = b.label();
    b.jump(Label::from_u32(theirs.as_u32()));
    b.place(ours);
    b.accept();
    b.finish().expect("a label by its number");
    assert_eq!(
      refused(|b| {
        let here = b.label();
        b.place(here);
        b.jump(here);
      }),
      bad
    );
    // Codes that are not the application's.
    for code in [0u32, 626, 5999, 7000, 7500] {
      let mut b = InstructionBuilder::new(&test_table());
      b.refuse_with(code);
      let e = b.finish().expect_err("code");
      assert_eq!(e.code, bad, "code {}", code);
    }
    // A column the table lacks; one that is no integer; one of 64 bits
    // unsigned read, which a register takes; a column written that is
    // not of 32 or 64 bits there is none of here, so the VARCHAR.
    assert_eq!(
      refused(|b| {
        b.read_column(0, 99);
        b.accept();
      }),
      err::IC_ERROR_NO_SUCH_FIELD
    );
    assert_eq!(
      refused(|b| {
        b.read_column(0, NAME);
        b.accept();
      }),
      err::IC_ERROR_NOT_SUPPORTED
    );
    assert_eq!(
      refused(|b| {
        b.set_null(0);
        b.write_column(NAME, 0);
        b.accept();
      }),
      err::IC_ERROR_NOT_SUPPORTED
    );
    let mut b = InstructionBuilder::new(&test_table());
    b.read_column(0, BIG);
    b.write_column(BIG, 0);
    b.accept();
    assert!(b.finish().is_ok());
    // A label not used need not be placed.
    let mut b = InstructionBuilder::new(&test_table());
    let _spare = b.label();
    b.accept();
    assert!(b.finish().is_ok());
  }

  #[test]
  fn a_program_too_long_is_called_too_long() {
    // 32 000 words are taken, one more is not; nor is a jump back over
    // more than a jump reaches, which is first of all too long.
    let build = |words: usize| {
      let mut b = InstructionBuilder::new(&test_table());
      let top = b.label();
      b.place(top);
      let mut i: usize = 2;
      while i < words {
        b.set_integer(0, 1);
        i += 1;
      }
      b.jump(top);
      b.accept();
      b.finish()
    };
    let p = build(32_000).expect("the longest");
    assert_eq!(p.words().len(), 32_000);
    assert_eq!(p.words()[31_998], 0x8000_0009 | (31_998 << 16));
    let e = build(32_001).expect_err("one more");
    assert_eq!(e.code, err::IC_ERROR_CONDITION_TOO_COMPLEX);
    let e = build(40_000).expect_err("a jump too far");
    assert_eq!(e.code, err::IC_ERROR_CONDITION_TOO_COMPLEX);
  }
}

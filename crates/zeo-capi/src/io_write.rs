//! `rb_io_puts`, `rb_io_print` and the rest of the writing family.
//!
//! MRI's own bodies, and they end in the receiver's `write` rather than in
//! its `puts`. The difference is not style: stringio registers
//! `rb_io_puts` AS `StringIO#puts`, so a body that sends `puts` calls itself
//! until the stack is gone.

use super::convert::{to_value, value_of};
use super::r#final::rb_f_sprintf;
use super::object::{args_of, send};
use super::value::{Q_NIL, Value};
use std::ffi::c_int;
use zeo_rt::{RubyValue, Signal};

fn write(out: &RubyValue, v: RubyValue) -> Result<RubyValue, Signal> {
    send(out, "write", &[v])
}

/// `rb_io_writev`: one `write` with every piece, or one per piece for a
/// `write` that takes a single argument.
fn write_all(out: &RubyValue, pieces: &[RubyValue]) -> Result<RubyValue, Signal> {
    if pieces.len() > 1 {
        let write_method = RubyValue::Symbol(zeo_rt::Symbol::intern("write"));
        let arity = send(&send(out, "method", &[write_method])?, "arity", &[])?;
        if matches!(arity, RubyValue::Int(1)) {
            for piece in pieces {
                write(out, piece.clone())?;
            }
            return Ok(RubyValue::Nil);
        }
    }
    send(out, "write", pieces)
}

/// The newline every line ends with, which is not `$/`: `rb_default_rs`.
fn newline() -> RubyValue {
    RubyValue::Str(zeo_rt::string_new("\n".to_string()))
}

/// One `puts` argument: an Array one element a line, `[...]` for an Array
/// inside itself, anything else through `to_s`.
fn put(out: &RubyValue, v: &RubyValue, open: &mut Vec<usize>) -> Result<(), Signal> {
    let array = match v {
        RubyValue::Array(a) => Some(a.clone()),
        RubyValue::Str(_) => None,
        _ => match zeo_rt::builtins::convert::check_to_ary(v)? {
            Some(RubyValue::Array(a)) => Some(a),
            _ => None,
        },
    };
    let line = match array {
        Some(a) => {
            let id = std::sync::Arc::as_ptr(&a) as usize;
            if open.contains(&id) {
                RubyValue::Str(zeo_rt::string_new("[...]".to_string()))
            } else {
                open.push(id);
                let items: Vec<RubyValue> = a.lock().iter().cloned().collect();
                let done = items.iter().try_for_each(|item| put(out, item, open));
                open.pop();
                return done;
            }
        }
        None => as_string(v)?,
    };
    let (empty, ended) = match &line {
        RubyValue::Str(s) => {
            let s = s.lock();
            (s.bytes().is_empty(), s.bytes().last() == Some(&b'\n'))
        }
        _ => (false, false),
    };
    match (empty, ended) {
        (true, _) => write(out, newline())?,
        (false, true) => write(out, line)?,
        (false, false) => write_all(out, &[line, newline()])?,
    };
    Ok(())
}

/// `rb_obj_as_string`.
fn as_string(v: &RubyValue) -> Result<RubyValue, Signal> {
    // SAFETY: `to_value` just made the handle.
    Ok(unsafe { value_of(super::object::rb_obj_as_string(to_value(v)?)) })
}

crate::cext_fn! {
    fn rb_io_puts(argc: c_int, argv: *const Value, io: Value) -> Value {
        // SAFETY: the caller's live `VALUE` and its own argument list.
        let (out, args) = unsafe { (value_of(io), args_of(argc, argv)) };
        if args.is_empty() {
            write(&out, newline())?;
        }
        for v in &args {
            put(&out, v, &mut Vec::new())?;
        }
        Ok(Q_NIL)
    }

    /// `rb_io_print`: the arguments with `$,` between them and `$\` after,
    /// or `$_` when there are none.
    fn rb_io_print(argc: c_int, argv: *const Value, io: Value) -> Value {
        // SAFETY: the caller's live `VALUE` and its own argument list.
        let (out, mut args) = unsafe { (value_of(io), args_of(argc, argv)) };
        let global = |name| zeo_rt::globals::global_get(0, name);
        if args.is_empty() {
            args.push(global("$_"));
        }
        for (i, v) in args.into_iter().enumerate() {
            let between = global("$,");
            if i > 0 && !between.is_nil() {
                write(&out, between)?;
            }
            write(&out, v)?;
        }
        let after = global("$\\");
        if !after.is_nil() {
            write(&out, after)?;
        }
        Ok(Q_NIL)
    }

    fn rb_io_printf(argc: c_int, argv: *const Value, io: Value) -> Value {
        // SAFETY: the caller's live `VALUE` and its own argument list.
        let (out, text) = unsafe { (value_of(io), value_of(rb_f_sprintf(argc, argv))) };
        write(&out, text)?;
        Ok(Q_NIL)
    }

    /// `rb_io_addstr(io, str)`: `IO#<<`, which answers the IO so writes
    /// chain.
    fn rb_io_addstr(io: Value, s: Value) -> Value {
        // SAFETY: two live `VALUE`s.
        let (out, s) = unsafe { (value_of(io), value_of(s)) };
        write(&out, s)?;
        Ok(io)
    }
}

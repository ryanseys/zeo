//! The class methods that open a file, do one thing with it and close it:
//! `IO.read`, `.binread`, `.write`, `.binwrite`, `.readlines`, `.foreach`.
//! `File` inherits all six.

use super::*;

/// The keywords of a whole-file method, as an options Hash.
fn options(opts: Option<&RubyValue>) -> Option<&crate::RHash> {
    match opts {
        Some(RubyValue::Hash(h)) => Some(h),
        _ => None,
    }
}

/// A file closed when its one use is over, however that ended.
struct Open(RubyValue);

impl Drop for Open {
    fn drop(&mut self) {
        // The use has its own answer by now; a close that fails adds nothing.
        let _ = close_io(&self.0);
    }
}

/// `FilePathValue`: these name a file, so an Integer is no descriptor here.
fn named(path: &RubyValue) -> Result<RubyValue, Signal> {
    let path = crate::builtins::file::path_arg(path, "open")?;
    Ok(RubyValue::Str(crate::string_new(path)))
}

/// `open_key_args`: the file, opened as the keywords say. `open_args:` carries
/// `open`'s own argument list instead.
fn open_with(path: &RubyValue, opts: Option<&RubyValue>) -> Result<Open, Signal> {
    let path = named(path)?;
    if let Some(h) = options(opts) {
        let list =
            crate::collections::hash_get(h, &RubyValue::Symbol(crate::Symbol::intern("open_args")));
        if !list.is_nil() {
            let list = convert::to_rary(&list)?.lock().to_vec();
            crate::builtins::check_arity(list.len(), 0, Some(3))?;
            let (args, opts) = match list.split_last() {
                Some((h @ RubyValue::Hash(_), rest)) => (rest, Some(h)),
                _ => (&list[..], None),
            };
            return open_path(&path, args.first(), args.get(1), opts).map(Open);
        }
    }
    open_path(&path, None, None, opts).map(Open)
}

fn seek_to(io: &RubyValue, offset: &RubyValue) -> Result<(), Signal> {
    seek_io(io, offset_of(offset)?, libc::SEEK_SET, "rb_io_seek")
}

fn length_of(v: Option<&RubyValue>) -> Result<Option<usize>, Signal> {
    match v.filter(|v| !v.is_nil()) {
        None => Ok(None),
        Some(v) => {
            let n = convert::to_index(v)?;
            match usize::try_from(n) {
                Ok(n) => Ok(Some(n)),
                Err(_) => Err(arg_error!("negative length {n} given")),
            }
        }
    }
}

/// `#read(length = nil)`.
pub(super) fn read_value(
    recv: &RubyValue,
    length: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let Some(n) = length_of(length)? else {
        return read_all(recv);
    };
    let bytes = read_bytes(recv, n)?;
    // At the end, a counted read answers nil where a whole one answers "".
    if bytes.is_empty() && n > 0 {
        return Ok(RubyValue::Nil);
    }
    Ok(binary(bytes))
}

/// Bytes a count cut out of a stream: a count can land mid-character, so
/// BINARY is all they can honestly be.
pub(super) fn binary(bytes: Vec<u8>) -> RubyValue {
    RubyValue::Str(crate::string_from_bytes(bytes, crate::encoding::ASCII_8BIT))
}

pub(super) fn read_file(
    path: &RubyValue,
    length: Option<&RubyValue>,
    offset: Option<&RubyValue>,
    opts: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let offset = offset.filter(|v| !v.is_nil());
    if let Some(v) = offset {
        let n = convert::to_index(v)?;
        if n < 0 {
            return Err(arg_error!("negative offset {n} given"));
        }
    }
    let file = open_with(path, opts)?;
    if let Some(v) = offset {
        seek_to(&file.0, v)?;
    }
    read_value(&file.0, length)
}

pub(super) fn binread_file(
    path: &RubyValue,
    length: Option<&RubyValue>,
    offset: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let mode = RubyValue::Str(crate::string_new("rb".to_string()));
    let file = Open(open_path(&named(path)?, Some(&mode), None, None)?);
    if let Some(v) = offset.filter(|v| !v.is_nil()) {
        seek_to(&file.0, v)?;
    }
    read_value(&file.0, length)
}

pub(super) fn write_file(
    path: &RubyValue,
    data: &RubyValue,
    offset: Option<&RubyValue>,
    opts: Option<&RubyValue>,
    binary: bool,
) -> Result<RubyValue, Signal> {
    let offset = offset.filter(|v| !v.is_nil());
    let key = RubyValue::Symbol(crate::Symbol::intern("mode"));
    let opts = match options(opts) {
        Some(h) => crate::hash_new(crate::hash_pairs(h)),
        None => crate::hash_new(Vec::new()),
    };
    if crate::hash_get(&opts, &key).is_nil() {
        // An offset patches a file in place, so only a write without one
        // empties it first.
        let truncate = if offset.is_none() { libc::O_TRUNC } else { 0 };
        let flags = libc::O_WRONLY | libc::O_CREAT | truncate;
        crate::hash_set(&opts, key, RubyValue::Int(i64::from(flags)));
    }
    let file = open_with(path, Some(&RubyValue::Hash(opts)))?;
    if binary {
        set_binmode(&file.0)?;
    }
    if let Some(v) = offset {
        seek_to(&file.0, v)?;
    }
    write_args(&file.0, std::slice::from_ref(data)).map(RubyValue::Int)
}

/// The rest of `file`'s lines, each handed to `f`.
fn each_line_of(
    file: &Open,
    how: &LineArgs,
    method: &str,
    mut f: impl FnMut(RubyValue) -> Result<(), Signal>,
) -> Result<(), Signal> {
    check_readable(&file.0)?;
    let how = how.for_encoding(read_encoding(&file.0))?;
    refuse_zero_limit(&how, method)?;
    while let Some(line) = next_line(&file.0, &how)? {
        f(line)?;
    }
    Ok(())
}

pub(super) fn readlines_of_file(
    path: &RubyValue,
    how: &LineArgs,
    opts: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let file = open_with(path, opts)?;
    let mut lines = Vec::new();
    each_line_of(&file, how, "readlines", |line| {
        lines.push(line);
        Ok(())
    })?;
    Ok(RubyValue::Array(crate::array_new(lines)))
}

pub(super) fn foreach_of_file(
    path: &RubyValue,
    how: &LineArgs,
    opts: Option<&RubyValue>,
    block: &crate::RProc,
) -> Result<RubyValue, Signal> {
    let file = open_with(path, opts)?;
    each_line_of(&file, how, "foreach", |line| {
        // `$_` is the line a block is being run for.
        crate::globals::set_last_line(line.clone());
        block.call(&[line]).map(|_| ())
    })?;
    crate::globals::set_last_line(RubyValue::Nil);
    Ok(RubyValue::Nil)
}

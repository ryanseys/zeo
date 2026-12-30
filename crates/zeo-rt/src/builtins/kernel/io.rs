//! `Kernel`'s output surface -- `puts`, `print`, `p`, `pp`, `warn`,
//! `format`/`printf` -- and the `$stdin` forwarder. The `ruby_module!` rows
//! stay in `mod.rs` and call these by bare name.

use super::*;

/// `gets`/`readline`/`readlines` against `$stdin` -- see their rows.
pub(super) fn stdin_send(name: &str, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    let stdin = crate::globals::global_get(0, "$stdin");
    crate::dispatch::send_value(&stdin, Symbol::intern(name), args, None)
}

/// `Kernel#puts`: `$stdout.puts`. `$stdout` may be any object with a `write`,
/// and one without a `puts` of its own is printed to by calling that.
pub fn kernel_puts(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    let target = crate::builtins::io::current_stdout();
    if crate::builtins::io::has_own_puts(&target) {
        return crate::dispatch::send_value(&target, Symbol::intern("puts"), args, None);
    }
    crate::builtins::io::io_puts(&target, args)?;
    Ok(RubyValue::Nil)
}

/// `Kernel#warn`: writes each message on its own line to `$stderr` and
/// returns nil. It does not double a trailing newline, the same rule `puts`
/// follows. The `uplevel:` keyword is not modelled, because kwargs never
/// reach the Kernel-function path.
pub fn kernel_warn(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    // A trailing keyword Hash (`category:`/`uplevel:`) is consumed, not printed.
    // CRuby leaves `Warning[:deprecated]` off by default (so a :deprecated
    // warning prints nothing), while :experimental and every other category
    // are on. The caller already evaluated the message arguments, so their
    // side effects happen regardless of suppression.
    let mut msgs = args;
    let mut uplevel: Option<usize> = None;
    if let Some(RubyValue::Hash(h)) = args.last() {
        let cat_key = RubyValue::Symbol(crate::Symbol::intern("category"));
        let up_key = RubyValue::Symbol(crate::Symbol::intern("uplevel"));
        let pairs = crate::hash_pairs(h);
        let is_kwargs = !pairs.is_empty()
            && pairs
                .iter()
                .all(|(k, _)| k.rb_eq(&cat_key) || k.rb_eq(&up_key));
        if is_kwargs {
            msgs = &args[..args.len() - 1];
            if let RubyValue::Symbol(s) = crate::hash_get(h, &cat_key)
                && s.name() == "deprecated"
            {
                return Ok(RubyValue::Nil);
            }
            if let RubyValue::Int(n) = crate::hash_get(h, &up_key)
                && n >= 0
            {
                uplevel = Some(n as usize);
            }
        }
    }
    let target = crate::builtins::io::current_stderr();
    let mut out = crate::builtins::io::Rendering::for_target(&target);
    // `uplevel: n` prefixes the first message with "file:line: warning: "
    // from the caller frame n levels up. This bare fn is folded into its
    // caller (no frame of its own), so the TOP frame is uplevel 0.
    if let Some(n) = uplevel
        && let Some(&(file, line, _)) = crate::frames::caller_frames(0).get(n)
    {
        out.push_str(&format!("{file}:{line}: warning: "))?;
    }
    // `rb_warn_m` renders its messages with `rb_io_puts` into a temp string,
    // so `warn` IS `puts` on stderr: an Array is one line per element
    // (recursively), an empty Array writes nothing, and a trailing newline is
    // never doubled. NO partial flush on a raising `to_s` -- CRuby renders
    // the whole message before its one write (unlike `puts`/`print`/`p`), so
    // nothing reaches stderr. And with no messages at all there is no write,
    // where bare `puts` would emit a newline.
    if msgs.is_empty() {
        return Ok(RubyValue::Nil);
    }
    out.puts(msgs)?;
    crate::builtins::io::write_bytes(&target, &out.bytes)?;
    Ok(RubyValue::Nil)
}

/// `Kernel#p`: each argument's INSPECT rendering on its own line; returns
/// nil / the single argument / the argument array (CRuby's exact shapes).
pub fn kernel_p(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    // CRuby's `rb_f_p` is a C frame: an `inspect` that raises shows
    // `in 'Kernel#p'` under the raising frame. Statically-emitted calls
    // bypass the dispatch boundary, so the frame is placed here.
    let _frame = crate::frames::synthetic_c_frame("Kernel#p");
    let target = crate::builtins::io::current_stdout();
    for a in args {
        crate::builtins::io::io_p(&target, a.try_inspect_string()?)?;
    }
    // `rb_p_result`: what `p` wrote is out, whatever `$stdout` buffers.
    crate::builtins::io::flush_stream(&target)?;
    // `p one` answers the one value, `p a, b` the Array -- `pack`'s rule.
    Ok(crate::builtins::enumerable::pack(args))
}

/// `Kernel#pp` -- for this runtime's value shapes, `p`'s rendering.
pub fn kernel_pp(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    kernel_p(args)
}

/// The raw bytes of an output-separator global (`$,`, `$\`), or `None` when it
/// is nil -- which is its default and the overwhelmingly common case, so the
/// caller adds nothing at all rather than an empty slice.
/// `$,` (the output FIELD separator) or `$\` (the output RECORD
/// separator) as raw bytes, or `None` when unset -- which is the default
/// for both. Ruby resolves them at the CALL, never at stream creation, so
/// every reader asks here.
pub(crate) fn output_separator(name: &str) -> Option<crate::enc::StrBuf> {
    if !crate::globals::separators_changed() {
        return None;
    }
    match crate::globals::global_get(0, name) {
        RubyValue::Str(s) => Some(s.lock().clone()),
        _ => None,
    }
}

/// `Kernel#print`: `$stdout.print`.
pub fn kernel_print(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    crate::builtins::io::io_print(&crate::builtins::io::current_stdout(), args)?;
    Ok(RubyValue::Nil)
}

/// `Kernel#format`/`sprintf`. The template converts through `to_str`.
pub fn kernel_format(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    let Some((template, args)) = args.split_first() else {
        return Err(arg_error!("too few arguments"));
    };
    let template = crate::builtins::convert::to_rstr(template)?;
    crate::builtins::format::sprintf(&template, args, None).map(RubyValue::Str)
}

/// `Kernel#printf`: to `$stdout`, or to a first argument that is not a String.
pub fn kernel_printf(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    match args {
        [] => Ok(RubyValue::Nil),
        [RubyValue::Str(_), ..] => printf_to(&crate::builtins::io::current_stdout(), args),
        [out, args @ ..] => printf_to(out, args),
    }
}

/// Formats `args` and hands the String to `out`'s own `write`.
pub(crate) fn printf_to(out: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    let text = kernel_format(args)?;
    crate::dispatch::send_value(out, crate::symbol::wk::write(), &[text], None)?;
    Ok(RubyValue::Nil)
}

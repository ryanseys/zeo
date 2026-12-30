//! The `&[Value]`-shaped Kernel intrinsics the emitter calls by name.

use super::dispatch::status_out;
use crate::RubyValue;

unsafe fn arg_view<'a>(argv: *const RubyValue, argc: usize) -> &'a [RubyValue] {
    if argc == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(argv, argc) }
    }
}

/// `Kernel#puts`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_kernel_puts(
    argv: *const RubyValue,
    argc: usize,
    out: *mut RubyValue,
) -> i32 {
    status_out(|| crate::kernel_puts(unsafe { arg_view(argv, argc) }), out)
}

/// `Kernel#p`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_kernel_p(
    argv: *const RubyValue,
    argc: usize,
    out: *mut RubyValue,
) -> i32 {
    status_out(|| crate::kernel_p(unsafe { arg_view(argv, argc) }), out)
}

/// `Kernel#print`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_kernel_print(
    argv: *const RubyValue,
    argc: usize,
    out: *mut RubyValue,
) -> i32 {
    status_out(|| crate::kernel_print(unsafe { arg_view(argv, argc) }), out)
}

/// Whether the flip-flop numbered `id` is currently latched on.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_flip_flop_on(id: u32) -> u8 {
    u8::from(crate::flipflop::flip_flop_on(id))
}

/// Latches the flip-flop numbered `id` on or off.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_flip_flop_set(id: u32, on: u8) {
    crate::flipflop::flip_flop_set(id, on != 0);
}

/// `eval(src, binding = nil, file = nil, line = nil)` and its reflective
/// spelling. `scope` is the Binding of the CALLING scope, which the call
/// site materializes so the source can read and write the caller's locals;
/// an explicit `binding` argument wins over it. Every optional slot is
/// `nil` when absent, exactly as `eval_value_in_scope` reads them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_value_in_scope(
    src: *const RubyValue,
    scope: *const RubyValue,
    binding: *const RubyValue,
    file: *const RubyValue,
    line: *const RubyValue,
    out: *mut RubyValue,
) -> i32 {
    let arg = |p: *const RubyValue| match unsafe { p.as_ref() } {
        Some(v) => v.clone(),
        None => RubyValue::Nil,
    };
    status_out(
        || crate::eval::eval_value_in_scope(arg(src), arg(scope), arg(binding), arg(file), arg(line)),
        out,
    )
}

/// `recv.instance_eval(source, ...)`, and `class_eval`/`module_eval`: the site
/// hands over its own Binding, whose locals and lexical classes the source
/// sees. A receiver that defines the name itself is called as usual, for
/// `caller`.
///
/// # Safety
/// `recv` and `scope` are live values, `argv` points at `argc` of them, and
/// `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_method_in_scope(
    recv: *const RubyValue,
    name: u32,
    argv: *const RubyValue,
    argc: usize,
    scope: *const RubyValue,
    caller: u32,
    out: *mut RubyValue,
) -> i32 {
    // SAFETY: the caller passes `argc` initialized values at `argv`.
    let args = unsafe { std::slice::from_raw_parts(argv, argc) };
    // SAFETY: both point at values the calling frame keeps alive.
    let (recv, scope) = unsafe { (&*recv, &*scope) };
    let name = crate::Symbol::from_u32(name);
    status_out(
        || crate::eval::eval_method_in_scope(recv, name, args, scope, caller),
        out,
    )
}

/// `eval(*args)` -- the splat-bearing spelling of the site above. `args`
/// is the Array the site built; the arity check happens inside.
///
/// # Safety
/// `args` is a live Array value and `scope` a live Binding value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_value_in_scope_argv(
    args: *const RubyValue,
    scope: *const RubyValue,
    out: *mut RubyValue,
) -> i32 {
    let scope = match unsafe { scope.as_ref() } {
        Some(v) => v.clone(),
        None => RubyValue::Nil,
    };
    let list: Vec<RubyValue> = match unsafe { args.as_ref() } {
        Some(RubyValue::Array(a)) => a.lock().iter().cloned().collect(),
        _ => Vec::new(),
    };
    status_out(|| crate::eval::eval_value_in_scope_argv(&list, scope), out)
}

/// Publish this scope's block channel (and, for a method, the argument
/// list and `super` target a bare `super` written in a snippet forwards)
/// for the length of the call -- emitted by any scope that lexically
/// contains a run-time `eval`. See `zeo_rt::eval::EvalHome`.
///
/// `args` null means a block's home: it publishes the block it inherited
/// and no `super` target, because a block carries neither.
///
/// # Safety
/// `blk` is null or a live block value; `args` is null or a live Array;
/// `kw` is null or a live Hash.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_home_push(
    blk: *const RubyValue,
    args: *const RubyValue,
    unmark: u8,
    kw: *const RubyValue,
    defining: u32,
    name: u32,
) {
    let block = match unsafe { blk.as_ref() } {
        Some(v) if !v.is_nil() => Some(v.clone()),
        _ => None,
    };
    let zsuper = match unsafe { args.as_ref() } {
        Some(RubyValue::Array(a)) => {
            let mut full: Vec<RubyValue> = a.lock().iter().cloned().collect();
            if unmark != 0 {
                crate::value::collections::unmark_kwargs_tail(&mut full);
            }
            if let Some(kw @ RubyValue::Hash(h)) = unsafe { kw.as_ref() }
                && !h.lock().is_empty()
            {
                crate::value::collections::hash_mark_kwargs(h);
                full.push(kw.clone());
            }
            Some((
                full,
                zeo_abi::ClassId(defining),
                crate::Symbol::from_u32(name),
            ))
        }
        _ => None,
    };
    crate::eval::home_push(block, zsuper);
}

/// The matching pop -- on every exit path of the scope that pushed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_home_pop() {
    crate::eval::home_pop();
}

/// This scope's LEXICAL class chain, innermost first -- what a string
/// `*_eval` called from here builds its cref against. Published by any
/// scope (method, block or class body) that lexically contains a run-time
/// eval call; the matching pop runs on every exit path.
///
/// # Safety
/// `ids` points at `len` readable class ids.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_cref_push(ids: *const u32, len: usize) {
    let chain = unsafe { std::slice::from_raw_parts(ids, len) };
    crate::eval::cref_push(chain.iter().map(|&id| zeo_abi::ClassId(id)).collect());
}

/// The matching pop for [`zeo_rt_cref_push`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_cref_pop() {
    crate::eval::cref_pop();
}

/// `block_given?` written at a snippet's own level.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_block_given() -> i8 {
    i8::from(matches!(
        crate::eval::home_block(),
        Some(RubyValue::Proc(_))
    ))
}

/// The enclosing method's block as a value -- what `&blk`, `yield`'s
/// `to_proc` and `defined?(yield)` in a snippet read.
///
/// # Safety
/// `out` is a live uninitialized value slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_home_block(out: *mut RubyValue) {
    let v = crate::eval::home_block().unwrap_or(RubyValue::Nil);
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// `yield args` written at a snippet's own level.
///
/// # Safety
/// `argv` covers `argc` live values; `out` is a live value slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_yield(
    argv: *const RubyValue,
    argc: usize,
    out: *mut RubyValue,
) -> i32 {
    let args = if argc == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(argv, argc) }
    };
    status_out(|| crate::eval::home_yield(args), out)
}

/// `defined?(super)` written at a snippet's own level.
///
/// # Safety
/// `recv` is the snippet's own `self`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_super_defined(recv: *const RubyValue) -> i8 {
    match unsafe { recv.as_ref() } {
        Some(v) => i8::from(crate::eval::home_super_defined(v)),
        None => 0,
    }
}

/// A bare `super` written at a snippet's own level.
///
/// # Safety
/// `recv` is the snippet's own `self`; `out` is a live value slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_super(recv: *const RubyValue, out: *mut RubyValue) -> i32 {
    let recv = match unsafe { recv.as_ref() } {
        Some(v) => v.clone(),
        None => RubyValue::Nil,
    };
    status_out(|| crate::eval::home_super(&recv), out)
}

/// A program with `using` sites: reserve their activation slots at boot.
#[unsafe(no_mangle)]
pub extern "C" fn zeo_rt_using_slots_ensure(n: u32) {
    crate::eval::ensure_using_slots(n);
}

/// `using M` written in a snippet: fill the site's activation slot.
///
/// # Safety
/// `module` is a live value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_using(module: *const RubyValue, slot: u32) -> i32 {
    super::dispatch::caught(|| {
        let m = match unsafe { module.as_ref() } {
            Some(v) => v.clone(),
            None => RubyValue::Nil,
        };
        match crate::eval::using_activate(slot, &m) {
            Ok(()) => zeo_abi::abi::STATUS_OK,
            Err(s) => {
                crate::signal::set_pending(s);
                zeo_abi::abi::STATUS_SIGNAL
            }
        }
    })
}

/// `using mod` a program resolves when it runs: `slot` is the site's, and
/// `module` holds the one argument.
///
/// # Safety
/// `recv` and `module` are live values; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_using_value(
    box_id: u32,
    recv: *const RubyValue,
    module: *const RubyValue,
    slot: u32,
    out: *mut RubyValue,
) -> i32 {
    // SAFETY: both point at values the calling frame keeps alive.
    let (recv, module) = unsafe { (&*recv, &*module) };
    status_out(
        || crate::eval::using_value(box_id, recv, module, slot),
        out,
    )
}

/// The next `Module#refine` this thread runs is the site `slot` belongs to:
/// the refinement is active inside its own block.
#[unsafe(no_mangle)]
pub extern "C" fn zeo_rt_refine_slot(slot: u32) {
    crate::eval::expect_refine(slot);
}

/// A call site in a snippet that one or more `using`s cover: the refined
/// bodies win where the receiver is of a refined class, and everything
/// else is the ordinary send. Same shape as `zeo_rt_refined_send_in`,
/// except that the candidates arrive as ACTIVATION SLOTS -- a snippet's
/// `using` names a run-time module, so what it refines is only known once
/// it has run.
///
/// # Safety
/// The send convention of `zeo_rt_refined_send_in`; `slots` covers
/// `n_slots` activation ids.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_refined_send(
    box_id: u32,
    recv: *const RubyValue,
    sym: u32,
    argv: *const RubyValue,
    argc: usize,
    kw: *const RubyValue,
    blk: *mut RubyValue,
    slots: *const u32,
    n_slots: usize,
    caller_class: u32,
    out: *mut RubyValue,
) -> i32 {
    let slots = if n_slots == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(slots, n_slots) }
    };
    let cands = crate::eval::using_candidates(slots);
    let mut args: Vec<RubyValue> = if argc == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(argv, argc) }.to_vec()
    };
    if let Some(kw @ RubyValue::Hash(h)) = unsafe { kw.as_ref() }
        && !h.lock().is_empty()
    {
        crate::value::collections::hash_mark_kwargs(h);
        args.push(kw.clone());
    }
    let block = if blk.is_null() {
        None
    } else {
        super::leakcheck::consumed(unsafe { &*blk });
        Some(unsafe { std::ptr::read(blk) })
    };
    status_out(
        || crate::dispatch::refined_send_in(
            box_id,
            unsafe { &*recv },
            crate::Symbol::from_u32(sym),
            &args,
            block,
            &cands,
            caller_class,
        ),
        out,
    )
}

/// [`zeo_rt_eval_refined_send`] with a runtime-built argument Array.
///
/// The snippet twin of `zeo_rt_refined_send_args_in`: a splat's element count
/// is a run-time number, so the site hands over an Array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_refined_send_args(
    box_id: u32,
    recv: *const RubyValue,
    sym: u32,
    args: *const RubyValue,
    unmark: u8,
    kw: *const RubyValue,
    blk: *mut RubyValue,
    slots: *const u32,
    n_slots: usize,
    caller_class: u32,
    out: *mut RubyValue,
) -> i32 {
    let slots = if n_slots == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(slots, n_slots) }
    };
    let cands = crate::eval::using_candidates(slots);
    let r = || unsafe {
        super::dispatch::with_array_args(args, unmark, kw, blk, |full, block| {
            crate::dispatch::refined_send_in(
                box_id,
                &*recv,
                crate::Symbol::from_u32(sym),
                full,
                block,
                &cands,
                caller_class,
            )
        })
    };
    status_out(r, out)
}

/// One statement hit -- emitted beside every `set_line` stamp of a
/// coverage-activated program, and nothing at all in one without.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_cov_line(file: *const u8, len: usize, line: u32) {
    #[cfg(feature = "ext-coverage")]
    crate::ext::coverage::cov_line(unsafe { super::static_str(file, len) }, line);
    // The symbol stays either way: an emitted program links against it, and
    // a runtime without the ext simply measures nothing.
    #[cfg(not(feature = "ext-coverage"))]
    let _ = (file, len, line);
}

/// A spliced file's top level is beginning: the file is reported iff
/// measurement is set up at this moment.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_cov_file_loaded(file: *const u8, len: usize) {
    #[cfg(feature = "ext-coverage")]
    crate::ext::coverage::cov_file_loaded(unsafe { super::static_str(file, len) });
    #[cfg(not(feature = "ext-coverage"))]
    let _ = (file, len);
}

//! Inline call-frame sequences -- the emitted twin of `zeo-rt`'s frame
//! hot path. A prologue fetches the thread's `FrameHot` header once
//! (`zeo_rt_frame_hot`), then pushes, pops and stamps lines through plain
//! loads and stores at the `zeo_abi::abi::FRAMEHOT_*`/`FRAME_*` offsets.
//!
//! Every sequence tests `GATE_FRAMES_INDIRECT` first and falls back to
//! the capi call when it is set: the call path is what fires `TracePoint`
//! events and consumes a pending frame label, and the bit is a monotone
//! latch, so an inline PUSH can never be paired with a stale pop -- a
//! frame pushed inline and popped after the latch flips goes through the
//! traced pop, which is CRuby's own "returns fire for frames entered
//! before the trace" rule.
//!
//! `top` is never cached across a call -- a callee can grow (move) the
//! buffer -- but the HEADER address is thread-stable (fibers swap its
//! contents, never the header), so one fetch per function is sound.
//!
//! The release-pool ops stay capi calls: `zeo_rt_pool_push` carries
//! leakcheck accounting an inline store would skip. The frame push only
//! READS the pool trio (the watermark stamp), which is accounting-free.

use super::ctx::Fx;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{self, InstBuilder, MemFlagsData, types};
use zeo_abi::abi as a;

/// The thread's `FrameHot` header address, fetched at most once per
/// function. Callers in the ENTRY REGION (the prologue) may fetch;
/// everyone else must use [`hot_of`] and fall back to the call form when
/// no prologue fetched it -- a fetch inside a branch arm would not
/// dominate later users.
pub(crate) fn fetch_frame_hot(fx: &mut Fx) -> ir::Value {
    if let Some(v) = fx.frame_hot {
        return v;
    }
    if outlined() {
        return fx.call_status("zeo_rt_frame_hot", &[]);
    }
    let v = fx.call_status("zeo_rt_frame_hot", &[]);
    fx.frame_hot = Some(v);
    v
}

/// The recursion guard, ahead of everything a prologue does: the stack
/// pointer against the header's floor, inline. `zeo_rt_stack_check` runs only
/// below it -- to raise, or to derive a new thread's floor. The body returns
/// its signal at once: no frame is pushed yet and nothing is owned.
pub(crate) fn emit_stack_check(fx: &mut Fx) {
    emit_stack_check_or(fx, |fx| {
        let one = fx.b.ins().iconst(types::I32, 1);
        fx.b.ins().return_(&[one]);
    });
}

/// [`emit_stack_check`] with the signal's return spelled by `raise`.
pub(crate) fn emit_stack_check_or(fx: &mut Fx, raise: impl FnOnce(&mut Fx)) {
    let ask = fx.b.create_block();
    let early = fx.b.create_block();
    let cont = fx.b.create_block();
    fx.b.set_cold_block(ask);
    fx.b.set_cold_block(early);
    if outlined() {
        fx.b.ins().jump(ask, &[]);
    } else {
        let hot = fetch_frame_hot(fx);
        let floor = fx.b.ins().load(
            fx.em.ptr,
            MemFlagsData::trusted(),
            hot,
            a::FRAMEHOT_STACK_FLOOR as i32,
        );
        let sp = fx.b.ins().get_stack_pointer(fx.em.ptr);
        let below = fx.b.ins().icmp(IntCC::UnsignedLessThan, sp, floor);
        fx.b.ins().brif(below, ask, &[], cont, &[]);
    }
    fx.b.switch_to_block(ask);
    let status = fx.call_status("zeo_rt_stack_check", &[]);
    fx.b.ins().brif(status, early, &[], cont, &[]);
    fx.b.switch_to_block(early);
    raise(fx);
    fx.b.switch_to_block(cont);
}

/// Let the prologue about to push a frame keep its address, for a body whose
/// landing block is reached only after that push. A frame pushed later inside
/// the body needs [`with_inner_frame`].
pub(crate) fn own_frame(fx: &mut Fx) {
    if !outlined() {
        fx.frame_top = Some(fx.b.declare_var(fx.em.ptr));
    }
}

/// Lower `f`, whose statements run under a frame of their own.
pub(crate) fn with_inner_frame<T>(fx: &mut Fx, f: impl FnOnce(&mut Fx) -> T) -> T {
    let outer = fx.frame_top.take();
    let r = f(fx);
    fx.frame_top = outer;
    r
}

/// Note the header's top as this body's own frame, right after a push.
fn keep_top(fx: &mut Fx, hot: ir::Value) {
    if let Some(var) = fx.frame_top {
        let top = fx.b.ins().load(
            fx.em.ptr,
            MemFlagsData::trusted(),
            hot,
            a::FRAMEHOT_TOP as i32,
        );
        fx.b.def_var(var, top);
    }
}

/// The already-fetched header, if the prologue fetched one.
fn hot_of(fx: &Fx) -> Option<ir::Value> {
    fx.frame_hot
}

/// `outline-frames`: emit the capi call form of every frame sequence
/// instead of the inline one, so the inline protocol can be PRICED.
///
/// Refusing to cache the header in the prologue is most of the switch --
/// every other site asks through [`hot_of`] and already falls back to its
/// call without one -- so only the prologue needs a second test.
fn outlined() -> bool {
    crate::debug_flags::debug(crate::debug_flags::DebugFlag::OutlineFrames)
}

/// `gates & GATE_FRAMES_INDIRECT`, as a branchable value.
fn indirect_bit(fx: &mut Fx) -> ir::Value {
    let base = fx.gates_base();
    let g =
        fx.b.ins()
            .load(types::I16, MemFlagsData::trusted(), base, 0);
    fx.b.ins()
        .band_imm_u(g, i64::from(a::GATE_FRAMES_INDIRECT_BIT))
}

/// The release-pool watermark: the words between the pool trio's base and
/// top (both null before the first pooled value, which makes it 0).
fn pool_words(fx: &mut Fx, hot: ir::Value) -> ir::Value {
    let fl = MemFlagsData::trusted();
    let pt =
        fx.b.ins()
            .load(fx.em.ptr, fl, hot, a::FRAMEHOT_POOL_TOP as i32);
    let pb =
        fx.b.ins()
            .load(fx.em.ptr, fl, hot, a::FRAMEHOT_POOL_BASE as i32);
    let bytes = fx.b.ins().isub(pt, pb);
    fx.b.ins()
        .ushr_imm_u(bytes, i64::from(a::POOL_MARK_SHIFT))
}

/// The inline store sequence: bounds test (full -> the capi push, which
/// grows), the five field stores plus the pool watermark, the bump.
fn push_stores(fx: &mut Fx, hot: ir::Value, args: &[ir::Value; 6]) {
    let fl = MemFlagsData::trusted();
    let top = fx.b.ins().load(fx.em.ptr, fl, hot, a::FRAMEHOT_TOP as i32);
    let end = fx.b.ins().load(fx.em.ptr, fl, hot, a::FRAMEHOT_END as i32);
    let full = fx.b.ins().icmp(IntCC::Equal, top, end);
    let grow = fx.b.create_block();
    let store = fx.b.create_block();
    let done = fx.b.create_block();
    fx.b.set_cold_block(grow);
    fx.b.ins().brif(full, grow, &[], store, &[]);

    fx.b.switch_to_block(grow);
    fx.call("zeo_rt_frame_push", args);
    keep_top(fx, hot);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(store);
    let [file_ptr, file_len, label_ptr, label_len, line_v, end_v] = *args;
    fx.b.ins()
        .store(fl, file_ptr, top, a::FRAME_FILE_PTR as i32);
    fx.b.ins()
        .store(fl, file_len, top, a::FRAME_FILE_LEN as i32);
    fx.b.ins()
        .store(fl, label_ptr, top, a::FRAME_METHOD_PTR as i32);
    fx.b.ins()
        .store(fl, label_len, top, a::FRAME_METHOD_LEN as i32);
    fx.b.ins().store(fl, line_v, top, a::FRAME_LINE as i32);
    fx.b.ins().store(fl, end_v, top, a::FRAME_END_LINE as i32);
    let words = pool_words(fx, hot);
    let mark = fx.b.ins().ireduce(types::I32, words);
    fx.b.ins().store(fl, mark, top, a::FRAME_POOL_MARK as i32);
    // An inline push takes no handed-over callee: arming one routes every
    // push through the capi call instead.
    let no_callee = fx.b.ins().iconst(types::I32, 0);
    fx.b.ins().store(fl, no_callee, top, a::FRAME_CALLEE as i32);
    let bumped = fx.b.ins().iadd_imm_s(top, a::FRAME_SIZE as i64);
    fx.b.ins().store(fl, bumped, hot, a::FRAMEHOT_TOP as i32);
    if let Some(var) = fx.frame_top {
        fx.b.def_var(var, bumped);
    }
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(done);
}

/// The method/block prologue: frame push + interrupt checkpoint. The
/// gated arm is `zeo_rt_frame_enter` (push and checkpoint fused, label
/// handover and trace events included); the fast arm stores the frame
/// inline and takes the inline checkpoint. Also fetches the header for
/// the function's later pops and line stamps.
///
/// `first_line` is the line of the body's first statement when the caller
/// knows it runs next. The fast arm pushes the frame already on that line,
/// which saves the statement its own gate test and store; the gated arm
/// stamps it separately, so a trace still sees the entry and then the line.
pub(crate) fn emit_frame_enter(fx: &mut Fx, args: &[ir::Value; 6], first_line: Option<u32>) {
    let stamp = first_line.map(|l| fx.b.ins().iconst(types::I32, i64::from(l)));
    let gated = |fx: &mut Fx| {
        let status = fx.call_status("zeo_rt_frame_enter", args);
        // Ahead of the checkpoint's own exit, which pops the frame too.
        if let Some(hot) = fx.frame_hot {
            keep_top(fx, hot);
        }
        fx.fallible(status);
        if let Some(line) = stamp {
            fx.call("zeo_rt_set_line", &[line]);
        }
    };
    if outlined() {
        gated(fx);
        return;
    }
    let hot = fetch_frame_hot(fx);
    let ind = indirect_bit(fx);
    let slow = fx.b.create_block();
    let fast = fx.b.create_block();
    let done = fx.b.create_block();
    fx.b.set_cold_block(slow);
    fx.b.ins().brif(ind, slow, &[], fast, &[]);

    fx.b.switch_to_block(slow);
    gated(fx);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(fast);
    let mut args = *args;
    args[4] = stamp.unwrap_or(args[4]);
    push_stores(fx, hot, &args);
    fx.check_ints();
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(done);
}

/// A bare frame push (the svar prologue keeps its push separate from the
/// checkpoint -- the svar scope push sits between them; a `class << self`
/// group pushes mid-body). Falls back to the plain call when no PROLOGUE
/// fetched the header -- only a prologue may fetch (domination).
pub(crate) fn emit_frame_push(fx: &mut Fx, args: &[ir::Value; 6]) {
    let Some(hot) = hot_of(fx) else {
        fx.call("zeo_rt_frame_push", args);
        return;
    };
    let ind = indirect_bit(fx);
    let slow = fx.b.create_block();
    let fast = fx.b.create_block();
    let done = fx.b.create_block();
    fx.b.set_cold_block(slow);
    fx.b.ins().brif(ind, slow, &[], fast, &[]);

    fx.b.switch_to_block(slow);
    fx.call("zeo_rt_frame_push", args);
    keep_top(fx, hot);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(fast);
    push_stores(fx, hot, args);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(done);
}

/// The epilogue pop: lower `top`, then drain the release pool to the
/// popped frame's watermark IF anything sits above it (the drain itself
/// stays the capi call -- it releases values). Falls back to the plain
/// call when the gate is set (traced pop) or no prologue fetched the
/// header (an epilogue block cannot fetch -- it would not dominate its
/// siblings).
pub(crate) fn emit_frame_pop(fx: &mut Fx) {
    let Some(hot) = hot_of(fx) else {
        fx.call("zeo_rt_frame_pop", &[]);
        return;
    };
    let ind = indirect_bit(fx);
    let slow = fx.b.create_block();
    let fast = fx.b.create_block();
    let done = fx.b.create_block();
    fx.b.set_cold_block(slow);
    fx.b.ins().brif(ind, slow, &[], fast, &[]);

    fx.b.switch_to_block(slow);
    fx.call("zeo_rt_frame_pop", &[]);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(fast);
    let fl = MemFlagsData::trusted();
    let top = if let Some(own) = fx.frame_top {
        fx.b.use_var(own)
    } else {
        let top = fx.b.ins().load(fx.em.ptr, fl, hot, a::FRAMEHOT_TOP as i32);
        let base = fx.b.ins().load(fx.em.ptr, fl, hot, a::FRAMEHOT_BASE as i32);
        let empty = fx.b.ins().icmp(IntCC::Equal, top, base);
        let pop = fx.b.create_block();
        fx.b.ins().brif(empty, done, &[], pop, &[]);
        fx.b.switch_to_block(pop);
        top
    };
    let lowered = fx.b.ins().iadd_imm_s(top, -(a::FRAME_SIZE as i64));
    fx.b.ins().store(fl, lowered, hot, a::FRAMEHOT_TOP as i32);
    let mark =
        fx.b.ins()
            .load(types::I32, fl, lowered, a::FRAME_POOL_MARK as i32);
    // Every frame this pops was pushed by the same body, inline or through
    // `zeo_rt_frame_push`, and both stamp a real watermark -- so `NO_MARK`
    // (a Rust-side frame's) is not a case here.
    let count = pool_words(fx, hot);
    let mark_w = fx.b.ins().uextend(types::I64, mark);
    let above = fx.b.ins().icmp(IntCC::UnsignedGreaterThan, count, mark_w);
    let drain = fx.b.create_block();
    fx.b.set_cold_block(drain);
    fx.b.ins().brif(above, drain, &[], done, &[]);

    fx.b.switch_to_block(drain);
    fx.call("zeo_rt_pool_reset", &[mark_w]);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(done);
}

/// The release-pool watermark, inline when a prologue fetched the
/// `FrameHot` header (see [`pool_words`]). Falls back
/// to the capi call without one. No gate test: the pool trio is plain
/// TLS data and the mark fires no events.
pub(crate) fn emit_pool_mark(fx: &mut Fx) -> ir::Value {
    let Some(hot) = hot_of(fx) else {
        return fx.call_status("zeo_rt_pool_mark", &[]);
    };
    pool_words(fx, hot)
}

/// Drain the release pool to `mark` IF anything sits above it -- the
/// early-out inline (a loop latch that pooled nothing skips the call
/// entirely), the drain itself staying the capi call because it
/// releases values. Falls back to the plain call without a header.
/// Skipping an empty drain is behaviorally identical: the runtime's
/// own `drain_to` starts with the same test.
pub(crate) fn emit_pool_reset(fx: &mut Fx, mark: ir::Value) {
    let Some(hot) = hot_of(fx) else {
        fx.call("zeo_rt_pool_reset", &[mark]);
        return;
    };
    let count = pool_words(fx, hot);
    let above = fx.b.ins().icmp(IntCC::UnsignedGreaterThan, count, mark);
    let drain = fx.b.create_block();
    let done = fx.b.create_block();
    fx.b.set_cold_block(drain);
    fx.b.ins().brif(above, drain, &[], done, &[]);

    fx.b.switch_to_block(drain);
    fx.call("zeo_rt_pool_reset", &[mark]);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(done);
}

/// A line stamp: store to the innermost frame's `line` field. Falls back
/// to the call under the gate (the traced stamp fires `:line` events) or
/// without a fetched header.
pub(crate) fn emit_set_line(fx: &mut Fx, line_v: ir::Value) {
    set_line_through(fx, "zeo_rt_set_line", line_v);
}

/// [`emit_set_line`] for a line no `TracePoint` reports.
pub(crate) fn emit_untraced_line(fx: &mut Fx, line_v: ir::Value) {
    set_line_through(fx, "zeo_rt_set_line_untraced", line_v);
}

fn set_line_through(fx: &mut Fx, entry: &'static str, line_v: ir::Value) {
    let Some(hot) = hot_of(fx) else {
        fx.call(entry, &[line_v]);
        return;
    };
    let ind = indirect_bit(fx);
    let slow = fx.b.create_block();
    let fast = fx.b.create_block();
    let done = fx.b.create_block();
    fx.b.set_cold_block(slow);
    fx.b.ins().brif(ind, slow, &[], fast, &[]);

    fx.b.switch_to_block(slow);
    fx.call(entry, &[line_v]);
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(fast);
    let fl = MemFlagsData::trusted();
    let top = if let Some(own) = fx.frame_top {
        fx.b.use_var(own)
    } else {
        let top = fx.b.ins().load(fx.em.ptr, fl, hot, a::FRAMEHOT_TOP as i32);
        // The body pushed the frame it stamps, so the stack is only empty
        // when thread teardown detached it -- and a detached trio is all
        // null.
        let stamp = fx.b.create_block();
        fx.b.ins().brif(top, stamp, &[], done, &[]);
        fx.b.switch_to_block(stamp);
        top
    };
    fx.b.ins().store(
        fl,
        line_v,
        top,
        (a::FRAME_LINE as i64 - a::FRAME_SIZE as i64) as i32,
    );
    fx.b.ins().jump(done, &[]);

    fx.b.switch_to_block(done);
}

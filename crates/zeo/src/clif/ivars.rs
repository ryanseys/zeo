//! Instance- and class-variable access: the compiled slot fast path and
//! the name-keyed overflow, plus the class that owns a `@@name`.

use super::ctx::Fx;
use super::ownership;
use crate::compiler::ClassId;
use crate::diagnostics::clif::CResult;
use crate::hir::NodeId;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{self, InstBuilder, MemFlagsData, types};
use zeo_abi::abi as a;

/// The receiver for a NAME-KEYED ivar access: `self`, or the `main`
/// object at the toplevel.
pub(crate) fn dyn_ivar_recv(fx: &mut Fx) -> cranelift_codegen::ir::Value {
    // Every scope's prologue seats its own `self`: `main` for the toplevel,
    // the receiver for a runtime-installed body, the class for a class
    // body, and the block fn's `self_` parameter for a block -- which is
    // what `instance_exec` REBINDS, so a re-homed block's `@x = 1` must
    // read it rather than assume the enclosing scope's.
    fx.self_ptr.expect("self_ptr is set in the prologue")
}

/// `@name` read into a fresh owned temp -- slot-indexed for a compiled
/// class; NAME-KEYED (fallible: the Ractor guard) for a native-backed one.
pub(crate) fn ivar_read_op(fx: &mut Fx, name: &str) -> CResult<super::operand::Operand> {
    use super::operand::{Operand, TagInfo};
    if fx.dyn_ivars || fx.self_is_dynamic || fx.self_is_class || fx.method_class.is_none() {
        // A `self_is_class` body's `@x` is a CLASS-level ivar; the runtime's
        // name-keyed path routes a `RubyValue::Class` receiver to `civars`,
        // so the same call serves both.
        //
        // A DYNAMIC self has no statically-known layout to take a slot
        // from at all: an `*_eval` or a `Ractor.new` block rebinds the
        // receiver, and the name-keyed entry carries CRuby's Ractor guard
        // with it.
        return name_keyed_ivar_read(fx, name);
    }
    let Some(slot) = ivar_slot_of(fx, name) else {
        return name_keyed_ivar_read(fx, name);
    };
    let self_ptr = fx.self_ptr.expect("self_ptr is set in the prologue");
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let ask = |fx: &mut Fx| {
        let slot_v = fx.b.ins().iconst(fx.em.ptr, slot as i64);
        fx.call("zeo_rt_ivar_get_slot", &[self_ptr, slot_v, out]);
    };
    match inline_self(fx, self_ptr) {
        None => ask(fx),
        Some(at) => {
            let cont = fx.b.create_block();
            read_slot(fx, &at, slot, out, cont);
            fx.b.switch_to_block(at.miss);
            ask(fx);
            fx.b.ins().jump(cont, &[]);
            fx.b.switch_to_block(cont);
        }
    }
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// `@name` through the runtime's NAME-keyed path: a native-backed or
/// class receiver, and any ivar the compiled layout has no slot for.
pub(super) fn name_keyed_ivar_read(fx: &mut Fx, name: &str) -> CResult<super::operand::Operand> {
    let recv = dyn_ivar_recv(fx);
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let bx = fx.box_v();
    let status = fx.call_status("zeo_rt_ivar_get_dyn", &[recv, nptr, nlen, bx, out]);
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(super::operand::Operand::Slot {
        ss,
        owned: true,
        tag: super::operand::TagInfo::Unknown,
    })
}

/// `@name = <op>`: the slot write MOVES the value in; the name-keyed
/// write BORROWS it (the runtime clones), so an owned operand parks in
/// the pool first -- the write's frozen check can raise.
pub(crate) fn ivar_write_op(fx: &mut Fx, name: &str, op: super::operand::Operand) -> CResult<()> {
    let slot = ivar_slot_of(fx, name);
    if slot.is_none()
        || fx.dyn_ivars
        || fx.self_is_dynamic
        || fx.self_is_class
        || fx.method_class.is_none()
    {
        let recv = dyn_ivar_recv(fx);
        let tag = op.tag();
        let ptr = ownership::borrow_ptr(fx, &op);
        if op.owned() {
            ownership::pool_owned(fx, ptr, tag);
        }
        let (nptr, nlen) = super::expr::rodata_name(fx, name);
        let bx = fx.box_v();
        let status = fx.call_status("zeo_rt_ivar_set_dyn", &[recv, nptr, nlen, bx, ptr]);
        fx.fallible(status);
        return Ok(());
    }
    let self_ptr = fx.self_ptr.expect("self_ptr is set in the prologue");
    let slot = slot.expect("the slotless case took the name-keyed path");
    let ptr = ownership::move_ptr(fx, &op);
    let ask = |fx: &mut Fx| {
        let slot_v = fx.b.ins().iconst(fx.em.ptr, slot as i64);
        let status = fx.call_status("zeo_rt_ivar_set_slot", &[self_ptr, slot_v, ptr]);
        fx.fallible(status);
    };
    let Some(at) = inline_self(fx, self_ptr) else {
        ask(fx);
        return Ok(());
    };
    let cont = fx.b.create_block();
    write_slot(fx, &at, slot, ptr, op.tag(), true, cont);
    fx.b.switch_to_block(at.miss);
    ask(fx);
    fx.b.ins().jump(cont, &[]);
    fx.b.switch_to_block(cont);
    Ok(())
}

/// [`inline_object`] for this body's own `self`.
fn inline_self(fx: &mut Fx, self_ptr: ir::Value) -> Option<SlotAt> {
    let class = fx.method_class?;
    inline_object(fx, self_ptr, class)
}

/// Where a compiled ivar slot lives, once [`inline_object`]'s test passed.
pub(super) struct SlotAt {
    /// The value's payload word, which the `OBJ_*` offsets count from.
    pub obj: ir::Value,
    /// The first slot's own offset from it.
    slots: usize,
    /// Reached when the test failed, with nothing done yet: the runtime call
    /// goes here.
    pub miss: ir::Block,
}

impl SlotAt {
    fn value(&self, slot: usize) -> usize {
        self.slots + slot * a::VALUE_SIZE
    }
}

/// Test that the Object at `ptr` keeps its ivars inline, laid out as an
/// instance of `class`, with no lock in front of them; continue where it
/// does. `None` when no test could say yes: a class too wide for inline
/// slots, or a body that never fetched the thread header.
///
/// The one compare is against the shape an instance of THIS class has. A
/// subclass with more ivars is laid out at another size, so its instances
/// miss and take the call -- slower, never wrong, since the slots a parent
/// declared are at the same index in every subclass.
pub(super) fn inline_object(fx: &mut Fx, ptr: ir::Value, class: ClassId) -> Option<SlotAt> {
    let hot = fx.frame_hot?;
    let class = fx.an.compiler.class(class);
    let rung = a::ivar_rung(class.hidden_ivars.len() + class.ivars.len())?;
    let fl = MemFlagsData::trusted();
    let shape = fx
        .b
        .ins()
        .load(fx.em.ptr, fl, ptr, 2 * a::PAYLOAD_OFFSET as i32);
    let want = fx.b.ins().load(
        fx.em.ptr,
        fl,
        hot,
        (a::FRAMEHOT_IVAR_SHAPES + rung * size_of::<u64>()) as i32,
    );
    let same = fx.b.ins().icmp(IntCC::Equal, shape, want);
    let hit = fx.b.create_block();
    let miss = fx.b.create_block();
    fx.b.set_cold_block(miss);
    fx.b.ins().brif(same, hit, &[], miss, &[]);
    fx.b.switch_to_block(hit);
    let obj = fx
        .b
        .ins()
        .load(fx.em.ptr, fl, ptr, a::PAYLOAD_OFFSET as i32);
    Some(SlotAt {
        obj,
        slots: a::obj_ivar_slots(rung),
        miss,
    })
}

/// Slot `slot` of the object at `at`, copied out to `out` with a count of
/// its own, then on to `cont`.
pub(super) fn read_slot(fx: &mut Fx, at: &SlotAt, slot: usize, out: ir::Value, cont: ir::Block) {
    let addr = fx.b.ins().iadd_imm_u(at.obj, at.value(slot) as i64);
    ownership::store_bits(
        fx,
        &super::operand::Operand::Ptr {
            addr,
            owned: false,
            tag: super::operand::TagInfo::Unknown,
        },
        out,
    );
    ownership::retain_if_heap(fx, out);
    fx.b.ins().jump(cont, &[]);
}

/// Store the value at `src` into slot `slot` of the object at `at` and go on
/// to `cont`, or leave for `at.miss` with nothing done.
///
/// An uncounted value over an uncounted value is stored in line, and any
/// other by one call that knows the slot. `owned` says that `src` gives its
/// count up to the slot; otherwise the slot takes one of its own. The slot has
/// to have been assigned before, since the first assignment stamps its order,
/// and the object must not be frozen.
pub(super) fn write_slot(
    fx: &mut Fx,
    at: &SlotAt,
    slot: usize,
    src: ir::Value,
    tag: super::operand::TagInfo,
    owned: bool,
    cont: ir::Block,
) {
    let fl = MemFlagsData::trusted();
    let byte = |fx: &mut Fx, base, off: usize| {
        let v = fx.b.ins().load(types::I8, fl, base, off as i32);
        fx.b.ins().uextend(types::I32, v)
    };
    let and_then = |fx: &mut Fx, ok| {
        let next = fx.b.create_block();
        fx.b.ins().brif(ok, next, &[], at.miss, &[]);
        fx.b.switch_to_block(next);
    };
    let stamp = byte(fx, at.obj, a::OBJ_IVAR_STAMPS + slot);
    and_then(fx, stamp);
    let frozen = byte(fx, at.obj, a::OBJ_FROZEN);
    let thawed = fx.b.ins().icmp_imm_u(IntCC::Equal, frozen, 0);
    and_then(fx, thawed);
    let dst = fx.b.ins().iadd_imm_u(at.obj, at.value(slot) as i64);
    let bits = match tag.heap() {
        Some(true) => None,
        known => {
            // One compare for both tags: a heap tag is the only kind with a
            // bit at or above `FIRST_HEAP_TAG`, a power of two.
            let mut tags = byte(fx, dst, a::TAG_OFFSET);
            if known.is_none() {
                let new = byte(fx, src, a::TAG_OFFSET);
                tags = fx.b.ins().bor(tags, new);
            }
            let first_heap = i64::from(a::FIRST_HEAP_TAG);
            let plain = fx
                .b
                .ins()
                .icmp_imm_u(IntCC::UnsignedLessThan, tags, first_heap);
            let bits = fx.b.create_block();
            let counted = fx.b.create_block();
            fx.b.ins().brif(plain, bits, &[], counted, &[]);
            fx.b.switch_to_block(counted);
            Some(bits)
        }
    };
    let moved = match owned {
        true => src,
        false => ownership::move_ptr(
            fx,
            &super::operand::Operand::Ptr {
                addr: src,
                owned: false,
                tag,
            },
        ),
    };
    fx.call("zeo_rt_slot_put", &[dst, moved]);
    fx.b.ins().jump(cont, &[]);
    let Some(bits) = bits else {
        return;
    };
    fx.b.switch_to_block(bits);
    ownership::store_bits(
        fx,
        &super::operand::Operand::Ptr {
            addr: src,
            owned: false,
            tag,
        },
        dst,
    );
    fx.b.ins().jump(cont, &[]);
}

const _: () = assert!(a::FIRST_HEAP_TAG.is_power_of_two());

/// `@name = value`: evaluate then write (see [`ivar_write_op`]).
pub(super) fn lower_ivar_write(fx: &mut Fx, name: &str, value: NodeId) -> CResult<()> {
    let op = super::expr::lower_expr(fx, value)?;
    ivar_write_op(fx, name, op)
}

/// The compiled slot `@name` occupies on this body's class, or `None` for
/// an ivar the class's list does not carry -- one a body only ever reads,
/// or one written on a receiver of another class. Those live in the same
/// object's name-keyed overflow (`set_named`/`get_named`), reached through
/// the name-keyed capi.
pub(super) fn ivar_slot_of(fx: &Fx, name: &str) -> Option<usize> {
    let class = fx.method_class?;
    // Only a COMPILED class carries a slot layout at run time. The
    // toplevel's own methods land on Object, whose instance is the runtime
    // `main` object -- analyze still lists the toplevel's ivars there, and
    // indexing them would read a layout no receiver has.
    let info = fx.an.compiler.class(class);
    if class == crate::compiler::OBJECT_CLASS || info.is_builtin || info.is_bootstrap {
        return None;
    }
    crate::analyze::class_query::slot_of(&fx.an.compiler, class, name)
}

/// The class that OWNS `@@name` at this lowering site: the lexically
/// enclosing class (`Object`
/// at the toplevel), looked through a `class << self` surrogate, then
/// resolved through the analyzer's `cvar_owners` claim map (a subclass
/// writing a parent-declared cvar stores on the parent).
pub(crate) fn cvar_owner(fx: &Fx, name: &str) -> u32 {
    // A snippet's cvar belongs to its cref, which is a RUN-TIME class the
    // fresh compiler has no entry for: no owner walk to do, and the
    // runtime's own `cvar_get`/`set` climb the live ancestry from there.
    if let Some(cid) = fx.eval_cref.as_ref().and_then(|c| c.chain.first().copied()) {
        return cid;
    }
    // Where the code was WRITTEN, never the receiver that reaches it: a
    // class method inherited by a subclass still reads its own class's
    // storage (`Sub.note` writes `Base`'s `@@subs`), so a materialized
    // copy's `defining_class` -- not `method_class` -- is the question.
    let defining = fx
        .defining_class
        .or(fx.method_class)
        .unwrap_or(crate::compiler::OBJECT_CLASS);
    let defining = if fx.an.compiler.is_singleton_surrogate(defining) {
        fx.an
            .compiler
            .class(defining)
            .lexical_parent
            .unwrap_or(defining)
    } else {
        defining
    };
    fx.an
        .compiler
        .class(defining)
        .cvar_owners
        .get(name)
        .copied()
        .unwrap_or(defining)
        .0
}

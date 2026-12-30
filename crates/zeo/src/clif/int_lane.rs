//! The INT LANE: a second body for a small arithmetic method, entered only
//! when every argument is an unboxed Int.
//!
//! The ordinary body takes each argument as a pointer to a 24-byte value and
//! answers through another one, so `fib(n - 1)` writes a value to memory for
//! the callee to test and read back, and the answer makes the same trip. The
//! lane is the same lowering of the same `def` under another signature:
//!
//! ```text
//! (self, hot, out, i64 x n) -> (code, payload)
//! ```
//!
//! `hot` is the thread header the caller already fetched. `code` is the
//! answer's tag with its payload beside it, and a heap answer is also moved
//! to `out`, whole. [`SIGNAL`] says the call raised.
//!
//! The ordinary body is always emitted too, and answers every other call:
//! dispatch, reflection, and a site whose argument turns out to be no Int.
//! The lane is a copy of the code, so it is kept to bodies that are small and
//! that hold nothing with an identity of its own (a block, a nested `def`, a
//! regexp's once-cache).

use super::ctx::{Fx, Local};
use super::module::Emitter;
use super::operand::{Operand, TagInfo};
use super::ownership;
use crate::analyze::Analyzed;
use crate::diagnostics::clif::{CResult, CodegenError};
use crate::hir::{HirNode, NodeId, Params};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{self, AbiParam, InstBuilder, MemFlagsData, types};
use cranelift_frontend::Variable;
use cranelift_module::{FuncId, Linkage, Module};
use zeo_abi::abi::{PAYLOAD_OFFSET, TAG_OFFSET, ValueTag};

/// A signal is pending, as status 1 says elsewhere. No tag is this large.
const SIGNAL: i64 = 0x100;

/// The registers left for arguments after `self`, `hot` and `out`.
const MAX_PARAMS: usize = 3;

/// The largest body worth a second copy, in HIR nodes.
const MAX_NODES: usize = 120;

fn lane_sig(em: &Emitter, arity: usize) -> ir::Signature {
    let mut sig = em.module.make_signature();
    for _ in 0..3 {
        sig.params.push(AbiParam::new(em.ptr));
    }
    for _ in 0..arity {
        sig.params.push(AbiParam::new(types::I64));
    }
    sig.returns.push(AbiParam::new(types::I64));
    sig.returns.push(AbiParam::new(types::I64));
    sig
}

/// Declare a lane beside `body` when the method is worth one.
/// `define_method_body` finds it by `body` and emits it.
pub(super) fn declare(
    em: &mut Emitter,
    analyzed: &Analyzed,
    body: FuncId,
    symbol: &str,
    params: &Params,
    stmts: &[NodeId],
    has_blk: bool,
) -> CResult<()> {
    if has_blk || !qualifies(analyzed, params, stmts) {
        return Ok(());
    }
    let sig = lane_sig(em, params.required.len());
    let lane = em
        .module
        .declare_function(symbol, Linkage::Local, &sig)
        .map_err(|e| CodegenError::internal(format!("declaring {symbol}: {e}")))?;
    em.int_lanes.insert(body, lane);
    Ok(())
}

fn qualifies(analyzed: &Analyzed, p: &Params, stmts: &[NodeId]) -> bool {
    let required_only = p.optional.is_empty()
        && p.rest.is_none()
        && p.post.is_empty()
        && p.keywords.is_empty()
        && p.keyword_rest.is_none()
        && p.block.is_none()
        && p.destructures.is_empty();
    if !required_only || p.required.is_empty() || p.required.len() > MAX_PARAMS {
        return false;
    }
    let distinct = p
        .required
        .iter()
        .enumerate()
        .all(|(i, n)| !p.required[..i].contains(n));
    if !distinct
        || crate::analyze::captures::body_contains_runtime_eval(&analyzed.compiler, stmts)
    {
        return false;
    }
    let mut scan = Scan {
        analyzed,
        params: &p.required,
        nodes: 0,
        arith: false,
    };
    // An assigned parameter needs storage, which is what the ordinary body
    // gives it.
    let mut assigned = crate::analyze::local_storage::Locals::default();
    for &n in stmts {
        crate::analyze::local_storage::collect_locals(&analyzed.compiler, n, &mut assigned);
    }
    stmts.iter().all(|&n| scan.simple(n))
        && scan.arith
        && !p.required.iter().any(|n| assigned.names().contains(n))
}

struct Scan<'a> {
    analyzed: &'a Analyzed,
    params: &'a [String],
    nodes: usize,
    /// Whether some parameter is an operand of an operator the emitter
    /// lowers inline -- what makes its being an Int worth knowing.
    arith: bool,
}

impl Scan<'_> {
    fn simple(&mut self, id: NodeId) -> bool {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return false;
        }
        let compiler = &self.analyzed.compiler;
        let ok = match &compiler.hir[id] {
            HirNode::IntegerLit(_)
            | HirNode::FloatLit(_)
            | HirNode::SymbolLit(_)
            | HirNode::NilLit
            | HirNode::BoolLit(_)
            | HirNode::And(..)
            | HirNode::Or(..)
            | HirNode::NotNil(_)
            | HirNode::If { .. }
            | HirNode::ArrayLit(_)
            | HirNode::StringLit(_)
            | HirNode::LocalRead(_)
            | HirNode::LocalWrite(..)
            | HirNode::IvarRead(_)
            | HirNode::IvarWrite(..)
            | HirNode::While { .. }
            | HirNode::Return(_)
            | HirNode::SelfRef
            | HirNode::Seq(_) => true,
            HirNode::Call {
                receiver,
                name,
                args,
                block,
                block_arg,
                ..
            } => {
                let is_param = |n: NodeId| {
                    matches!(&compiler.hir[n], HirNode::LocalRead(l) if self.params.contains(l))
                };
                if let (Some(r), [crate::hir::ArrayElem::Single(a)]) = (receiver, args.as_slice())
                    && super::binop::is_operator(compiler, name)
                    && (is_param(*r) || is_param(*a))
                {
                    self.arith = true;
                }
                block.is_none() && block_arg.is_none()
            }
            _ => false,
        };
        if !ok {
            return false;
        }
        let mut children = Vec::new();
        compiler.hir[id].for_each_child(&mut |c| children.push(c));
        children.into_iter().all(|c| self.simple(c))
    }
}

/// The registers a lane answers in, and the address for what does not fit.
#[derive(Clone, Copy)]
pub(crate) struct Answer {
    code: Variable,
    payload: Variable,
    out: ir::Value,
}

/// What a lane's prologue binds: the header it was handed, each parameter as
/// the bare number it is, and where the answer goes.
pub(super) fn bind_entry(fx: &mut Fx, params: &Params, entry: &[ir::Value]) {
    fx.frame_hot = Some(entry[1]);
    for (name, &v) in params.required.iter().zip(&entry[3..]) {
        fx.locals.insert(name.clone(), Local::Int(v));
    }
    let (code, payload) = (
        fx.b.declare_var(types::I64),
        fx.b.declare_var(types::I64),
    );
    fx.lane = Some(Answer {
        code,
        payload,
        out: entry[2],
    });
    set_answer(fx, i64::from(ValueTag::Nil as u8), None);
}

fn set_answer(fx: &mut Fx, code: i64, payload: Option<ir::Value>) {
    let a = fx.lane.expect("a lane set its answer up in the prologue");
    let code = fx.b.ins().iconst(types::I64, code);
    fx.b.def_var(a.code, code);
    fx.b.def_var(a.payload, payload.unwrap_or(code));
}

/// Make the lane's answer the pending signal.
pub(super) fn answer_signal(fx: &mut Fx) {
    set_answer(fx, SIGNAL, None);
}

/// Make the lane's answer `op`. A heap value moves to `out`; its tag and
/// payload go in the registers as well, as they do for any other.
pub(super) fn answer(fx: &mut Fx, op: &Operand) {
    let a = fx.lane.expect("a lane set its answer up in the prologue");
    let (tag, payload) = ownership::pair_of(fx, op);
    fx.b.def_var(a.code, tag);
    fx.b.def_var(a.payload, payload);
    if op.owned() {
        fx.owned_consumed += 1;
    }
    let heap = match op.tag().heap() {
        Some(false) => return,
        _ => ownership::heap_bit(fx, tag),
    };
    let boxed = fx.b.create_block();
    let done = fx.b.create_block();
    fx.b.ins().brif(heap, boxed, &[], done, &[]);
    fx.b.switch_to_block(boxed);
    let src = match *op {
        Operand::Regs { ss, .. } => fx.slot_addr(ss, 0),
        _ => ownership::addr_of(fx, op),
    };
    if !op.owned() {
        fx.call("zeo_rt_retain", &[src]);
    }
    ownership::copy_words(&mut fx.b, src, a.out);
    fx.b.ins().jump(done, &[]);
    fx.b.switch_to_block(done);
}

/// Raise out of a lane before it has a frame.
pub(super) fn return_signal(fx: &mut Fx) {
    let code = fx.b.ins().iconst(types::I64, SIGNAL);
    fx.b.ins().return_(&[code, code]);
}

/// The end of a lane's epilogue.
pub(super) fn emit_return(fx: &mut Fx) {
    let a = fx.lane.expect("a lane set its answer up in the prologue");
    let code = fx.b.use_var(a.code);
    let payload = fx.b.use_var(a.payload);
    fx.b.ins().return_(&[code, payload]);
}

/// A call that went to a lane, and where its answer is awaited.
pub(super) struct LaneCall {
    /// Takes the answer's tag and payload.
    pub join: ir::Block,
    /// Whether an argument may turn out to be no Int, so that the ordinary
    /// call has still to be emitted here.
    pub falls_through: bool,
}

/// Call `body`'s lane with `args`, when it has one and each of them may be an
/// Int, and go on to the answer's `join`. A heap answer is owned at `out`.
pub(super) fn try_call(
    fx: &mut Fx,
    body: FuncId,
    self_ptr: ir::Value,
    args: &[Operand],
    out: ir::Value,
) -> Option<LaneCall> {
    const INT: u8 = ValueTag::Int as u8;
    let &lane = fx.em.int_lanes.get(&body)?;
    let hot = fx.frame_hot?;
    let could_be = |a: &Operand| matches!(a.tag(), TagInfo::Known(INT) | TagInfo::Unknown);
    if !args.iter().all(could_be) {
        return None;
    }
    let join = fx.b.create_block();
    fx.b.append_block_param(join, types::I64);
    fx.b.append_block_param(join, types::I64);
    let mut boxed = None;
    let mut call_args = vec![self_ptr, hot, out];
    for a in args {
        if a.tag() == TagInfo::Unknown {
            let boxed = *boxed.get_or_insert_with(|| fx.b.create_block());
            let tag = match *a {
                Operand::Regs { tag, .. } => tag,
                _ => {
                    let addr = ownership::addr_of(fx, a);
                    fx.b.ins()
                        .load(types::I8, MemFlagsData::trusted(), addr, TAG_OFFSET as i32)
                }
            };
            let is_int = fx.b.ins().icmp_imm_u(IntCC::Equal, tag, i64::from(INT));
            let next = fx.b.create_block();
            fx.b.ins().brif(is_int, next, &[], boxed, &[]);
            fx.b.switch_to_block(next);
        }
        call_args.push(match *a {
            Operand::Int(v) => v,
            Operand::Regs { payload, .. } => payload,
            _ => {
                let addr = ownership::addr_of(fx, a);
                fx.b.ins().load(
                    types::I64,
                    MemFlagsData::trusted(),
                    addr,
                    PAYLOAD_OFFSET as i32,
                )
            }
        });
    }
    let fref = fx.em.module.declare_func_in_func(lane, fx.b.func);
    let inst = fx.b.ins().call(fref, &call_args);
    let [code, payload] = *fx.b.func.dfg.inst_results(inst) else {
        unreachable!("a lane answers a code and a payload");
    };
    let raised = fx.b.ins().icmp_imm_u(IntCC::Equal, code, SIGNAL);
    fx.fallible(raised);
    fx.b.ins().jump(join, &[code.into(), payload.into()]);
    if let Some(b) = boxed {
        fx.b.switch_to_block(b);
    }
    Some(LaneCall {
        join,
        falls_through: boxed.is_some(),
    })
}

/// The owned answer `join` receives, whose heap form is in `ss`.
pub(super) fn joined(fx: &mut Fx, join: ir::Block, ss: ir::StackSlot) -> Operand {
    fx.b.switch_to_block(join);
    fx.owned_created += 1;
    let [tag, payload] = *fx.b.block_params(join) else {
        unreachable!("the join takes the answer's two words");
    };
    Operand::Regs {
        tag,
        payload,
        ss,
        owned: true,
    }
}

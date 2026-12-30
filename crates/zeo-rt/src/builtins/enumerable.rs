//! `Enumerable`, implemented in Rust -- the direct
//! analog of CRuby's `enum.c`, which implements every Enumerable method as
//! C code driving the receiver's own `each` via
//! `rb_block_call(obj, id_each, ..., callback, memo)`. Here: each method
//! calls `send_value(recv, :each, &[], Some(<rust-built Proc>))`, with
//! captured state in `Arc<Mutex<...>>` cells instead of a `MEMO`, and
//! early termination via `Err(Signal::Break(Nil))` from the internal proc
//! -- the exact analogue of `rb_iter_break()` (which also carries no
//! meaningful value in enum.c: every callback stores its answer into the
//! MEMO first and breaks with Qnil; the outer method reads the state).
//!
//! Reached ONLY through dynamic dispatch (`send`'s fallback for an Object
//! whose registered ancestors include `ENUMERABLE_CLASS`, and
//! `send_value`'s fallback for the builtin Array/Hash/Range receivers --
//! real Ruby's own `include Enumerable` set). `include Enumerable` on a
//! user class works purely via method dispatch on `:each`, exactly like
//! CRuby ("nothing is registered anywhere -- enum.c only ever does
//! rb_block_call(obj, id_each, ...)").
//!
//! **Element packing** (CRuby's `rb_enum_values_pack`, enum.c:52-62): when
//! `each` yields N raw values, the Enumerable-level ELEMENT is N==0 ->
//! nil, N==1 -> the value, N>1 -> an Array (so `Hash#each`'s two-value
//! yields make the element `[k, v]`). Methods that consume the element as
//! a value (to_a/include?/find/first/reduce/min/max/sum, and
//! select/reject's RESULT arrays) use the packed form. The USER's block gets
//! whichever `enum.c` hands it: the raw values from `rb_yield_values2`
//! (map/count/find_index/any?...), the packed element from `enum_yield`
//! (select/find/partition/group_by/sort_by...). A block with several
//! parameters cannot tell; one with a single parameter can.
//!
//! **Blockless forms return real Enumerators** (via the
//! `block_or_enum!` early return): each captures `(recv, method, args)`
//! and re-invokes the method when iterated -- see
//! `builtins::enumerator`'s module docs for the fiber-backed external
//! iteration behind `#next`/`#peek`.

use crate::builtins::block_or_enum;
use crate::builtins::{arg_error, arity_err, check_arity, type_error};
use crate::collections::array_new;
use crate::dispatch::send_value;
use crate::signal::Signal;
use crate::value::RubyValue;
use crate::{RProc, Symbol};
use parking_lot::Mutex;
use std::sync::Arc;
use zeo_macros::ruby_module;

/// Compat shim over the generated `lookup` table, for the runtime's
/// internal callers (`range`/`array`/`kernel` forward whole-collection
/// methods here). `None` = not an Enumerable method this runtime implements
/// (the caller falls through to its `NoMethodError` path) -- the table
/// below is the SINGLE source of truth for what Enumerable supports;
/// the compiler deliberately keeps no mirror list.
pub(crate) fn enumerable_send(
    recv: &RubyValue,
    name: &str,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Option<Result<RubyValue, Signal>> {
    lookup(name).map(|f| f(recv, args, block))
}

/// CRuby's `rb_enum_values_pack` rule -- see the module docs. Shared
/// with `enumerator`'s with_index/with_object wrappers.
pub(crate) fn pack(args: &[RubyValue]) -> RubyValue {
    match args.len() {
        0 => RubyValue::Nil,
        1 => args[0].clone(),
        _ => RubyValue::Array(array_new(args.to_vec())),
    }
}

/// Where one of these bodies gets its elements.
///
/// `Enumerable#map` on an arbitrary object must SEND `each` -- that is the
/// whole contract of the module. But a row ruby declares on the class itself
/// walks that class's own storage: `rb_ary_collect` never calls `each`, so a
/// runtime `Array#each` override must not reach `Array#map`. The two share
/// every body here and differ only in this.
#[derive(Clone, Copy)]
pub(crate) struct Src<'a> {
    /// Always the real receiver -- an enumerator built for a missing block,
    /// and a row answering `recv`, both need it whichever way iteration goes.
    pub(crate) recv: &'a RubyValue,
    own: Option<&'a Own>,
    /// What `each` is sent with: the methods that take arguments of their own
    /// choosing (`to_a(*args)`, `each_with_index(*args)`) forward them there.
    args: &'a [RubyValue],
}

impl<'a> Src<'a> {
    pub(crate) fn sending(recv: &'a RubyValue) -> Src<'a> {
        Src::forwarding(recv, &[])
    }

    pub(crate) fn forwarding(recv: &'a RubyValue, args: &'a [RubyValue]) -> Src<'a> {
        Src {
            recv,
            own: None,
            args,
        }
    }

    pub(crate) fn own(recv: &'a RubyValue, own: &'a Own) -> Src<'a> {
        Src {
            recv,
            own: Some(own),
            args: &[],
        }
    }
}

/// Storage a row reads directly instead of sending `each`.
pub(crate) enum Own {
    /// A LIVE view of an Array, re-read per index -- `rb_ary_collect` tests
    /// `RARRAY_LEN` every iteration, so appending from inside the block
    /// iterates the appended tail and shrinking stops early. `Array#each`
    /// works the same way, and for the same reason: a whole-Vec snapshot per
    /// call made every Enumerable method driving it quadratic.
    Array(crate::RArray),
    /// A materialized list -- a Hash's pairs, or a bounded Range's values.
    /// Both are snapshots in CRuby too (a Hash raises outright if the block
    /// mutates it; a Range has no storage to mutate).
    List(Vec<RubyValue>),
}

/// The storage a receiver's OWN rows iterate, or `None` for a receiver with
/// none to read -- which sends `each` instead, exactly as before.
///
/// A Hash pair arrives as one two-element Array rather than two yielded
/// values. `pack` collapses the two shapes to the same thing and a block
/// autosplats either, so no body can tell them apart.
///
/// An endless or beginless Range has no finite storage, so it stays on `each`.
pub(crate) fn own_elements(recv: &RubyValue) -> Option<Own> {
    match recv {
        RubyValue::Array(a) => Some(Own::Array(a.clone())),
        RubyValue::Hash(h) => Some(Own::List(
            crate::collections::hash_pairs_snapshot(h)
                .into_iter()
                .map(|(k, v)| RubyValue::Array(array_new(vec![k, v])))
                .collect(),
        )),
        RubyValue::Range(..) => crate::builtins::range::finite_values(recv).map(Own::List),
        _ => None,
    }
}

/// Run an Enumerable body over the receiver's OWN storage -- the body of a
/// row ruby declares on the class itself rather than inheriting.
///
/// `$call` is the shared implementation, given a `Src` bound as `$src`. A
/// receiver with no readable storage (an endless Range) falls back to sending
/// `each`, which is what every one of these rows did before.
macro_rules! own_row {
    ($recv:expr, |$src:ident| $call:expr) => {{
        let __own = $crate::builtins::enumerable::own_elements($recv);
        let $src = match &__own {
            Some(elems) => $crate::builtins::enumerable::Src::own($recv, elems),
            None => $crate::builtins::enumerable::Src::sending($recv),
        };
        $call
    }};
}
pub(crate) use own_row;

/// Drives iteration with `f` as the block; `f` returning
/// `Err(Signal::Break(_))` terminates early and is swallowed here (the
/// `rb_iter_break()` analogue -- results travel through captured state, never
/// the break payload). Any other signal (a raise, a `break` from the USER's
/// block targeting the enclosing call, `Signal::Return`) propagates untouched.
/// [`for_each`] with the accumulator owned by the DRIVER rather than by the
/// caller's closure.
///
/// `for_each`'s `Send + Sync + 'static` bound exists only for the arm that
/// wraps the closure in an `RProc` and hands it to a user-defined `each`. The
/// own-collection arm -- an `Array`, a `Hash`, an already-materialized list,
/// which is what a receiver almost always is -- calls the closure directly in
/// a plain loop. But the bound forced every caller to reach its accumulator
/// through an `Arc<Mutex<_>>` anyway, so that fast arm paid a `parking_lot`
/// acquire/release pair PER ELEMENT for state only one thread can see (and
/// `sum_own` paid two, for its take/re-store dance).
///
/// Split into `compute` and `absorb` for one reason: the block call must
/// never happen with the accumulator locked, or a block that re-enters the
/// same driver deadlocks. `compute` may call the block and holds nothing;
/// `absorb` holds the accumulator and never calls anything. On the own arm
/// there is no lock at all, and `&mut acc` cannot alias -- a reentrant call
/// is a different `fold_each` with an accumulator of its own.
fn fold_each<A, T>(
    src: Src<'_>,
    init: A,
    compute: impl Fn(&[RubyValue]) -> Result<T, Signal> + Send + Sync + 'static,
    absorb: impl Fn(&mut A, T) -> Result<(), Signal> + Send + Sync + 'static,
) -> Result<A, Signal>
where
    A: Send + 'static,
    T: Send + 'static,
{
    if src.own.is_some() {
        let acc = std::cell::RefCell::new(init);
        for_each_own(src, |yielded| {
            let t = compute(yielded)?;
            absorb(&mut acc.borrow_mut(), t)
        })?;
        return Ok(acc.into_inner());
    }
    let cell = Arc::new(Mutex::new(init));
    let c2 = cell.clone();
    for_each(src, move |yielded| {
        let t = compute(yielded)?;
        absorb(&mut c2.lock(), t)?;
        Ok(RubyValue::Nil)
    })?;
    Ok(Mutex::into_inner(Arc::into_inner(cell).expect(
        "the driver is the sole owner once for_each has returned",
    )))
}

/// The own-collection half of [`for_each`], with no bound on `f` beyond what
/// a plain loop needs. Only reachable when `src.own` is set.
fn for_each_own(
    src: Src<'_>,
    mut f: impl FnMut(&[RubyValue]) -> Result<(), Signal>,
) -> Result<(), Signal> {
    let own = src
        .own
        .expect("for_each_own is only called on an own source");
    // The lock is never held across the block call, so a block that reads or
    // writes the receiver cannot deadlock -- `Array#each`'s rule.
    let mut i = 0usize;
    loop {
        let e = match own {
            Own::Array(a) => match a.lock().get(i) {
                Some(e) => e.clone(),
                None => break,
            },
            Own::List(v) => match v.get(i) {
                Some(e) => e.clone(),
                None => break,
            },
        };
        match f(std::slice::from_ref(&e)) {
            Ok(()) => {}
            Err(Signal::Break(_)) => return Ok(()),
            Err(other) => return Err(other),
        }
        i += 1;
    }
    Ok(())
}

fn for_each(
    src: Src<'_>,
    f: impl Fn(&[RubyValue]) -> Result<RubyValue, Signal> + Send + Sync + 'static,
) -> Result<(), Signal> {
    if let Some(own) = src.own {
        // The lock is never held across the block call, so a block that reads
        // or writes the receiver cannot deadlock -- `Array#each`'s rule.
        let mut i = 0usize;
        loop {
            let e = match own {
                Own::Array(a) => match a.lock().get(i) {
                    Some(e) => e.clone(),
                    None => break,
                },
                Own::List(v) => match v.get(i) {
                    Some(e) => e.clone(),
                    None => break,
                },
            };
            match f(std::slice::from_ref(&e)) {
                Ok(_) => {}
                Err(Signal::Break(_)) => return Ok(()),
                Err(other) => return Err(other),
            }
            i += 1;
        }
        return Ok(());
    }
    let proc_: RProc = RProc::new(f);
    match send_value(
        src.recv,
        crate::symbol::wk::each(),
        src.args,
        Some(RubyValue::Proc(proc_)),
    ) {
        Ok(_) => Ok(()),
        Err(Signal::Break(_)) => Ok(()),
        Err(other) => Err(other),
    }
}

/// How a `for` loop's target list takes what `each` yields. Real Ruby's
/// `for x in obj` compiles to nothing more than `obj.each { |x| ... }`
/// (`compile_iter`, compile.c:8548), so the two spellings differ exactly as
/// the two block parameter lists do.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ForBind {
    /// `for x in obj` -- ONE parameter, so a multi-value yield binds its
    /// first value and drops the rest. It does NOT pack: `yield 1, 2, 3`
    /// leaves `x` as `1`, not `[1, 2, 3]`.
    First,
    /// `for k, v in obj` -- several, so a multi-value yield packs into the
    /// Array the destructure then splits (and a single yielded Array is
    /// auto-splatted, which is what makes `for k, v in hash` work).
    Packed,
}

/// Every value `recv`'s `each` yields, in order -- the primitive a `for` loop
/// over an arbitrary object needs. `for` works on ANY receiver answering
/// `each`, and one that doesn't raises NoMethodError at runtime.
pub fn each_values(recv: &RubyValue, bind: ForBind) -> Result<Vec<RubyValue>, Signal> {
    let out: Arc<Mutex<Vec<RubyValue>>> = Arc::new(Mutex::new(Vec::new()));
    let out2 = out.clone();
    for_each(Src::sending(recv), move |yielded| {
        out2.lock().push(match bind {
            ForBind::First => yielded.first().cloned().unwrap_or(RubyValue::Nil),
            ForBind::Packed => pack(yielded),
        });
        Ok(RubyValue::Nil)
    })?;
    let items = std::mem::take(&mut *out.lock());
    Ok(items)
}

/// A user block called from inside a `for_each` driver.
///
/// A `break <v>` in it ends the whole Enumerable call with `v` (CRuby's
/// TAG_BREAK), but `for_each` reads any `Break` as its own early stop. So the
/// value is stashed here, the driver is stopped with a bare one, and the
/// method answers through [`UserBlock::finish`]. A raise passes untouched.
#[derive(Clone)]
struct UserBlock {
    proc_: RProc,
    broke: Arc<Mutex<Option<RubyValue>>>,
}

impl UserBlock {
    fn new(proc_: RProc) -> UserBlock {
        UserBlock {
            proc_,
            broke: Arc::default(),
        }
    }

    /// The block of a method where it is optional.
    fn given(block: Option<RubyValue>) -> Option<UserBlock> {
        match block {
            Some(RubyValue::Proc(p)) => Some(UserBlock::new(p)),
            _ => None,
        }
    }

    /// `rb_yield_values2`: the block sees the values exactly as yielded, so a
    /// lone parameter takes the first of several.
    fn call(&self, args: &[RubyValue]) -> Result<RubyValue, Signal> {
        match self.proc_.call(args) {
            Err(Signal::Break(v)) => {
                *self.broke.lock() = Some(v);
                Err(Signal::Break(RubyValue::Nil))
            }
            other => other,
        }
    }

    /// `enum_yield`: the block sees the ELEMENT, so a lone parameter takes
    /// several yielded values as one Array. Several parameters split it again,
    /// and a lambda -- which splits nothing -- is handed them apart.
    fn call_packed(&self, yielded: &[RubyValue]) -> Result<RubyValue, Signal> {
        if yielded.len() < 2 || (self.proc_.is_lambda() && !matches!(self.proc_.arity(), 1 | -1)) {
            return self.call(yielded);
        }
        self.call(&[pack(yielded)])
    }

    /// The method's answer, unless the user's block broke.
    fn finish(&self, answer: impl FnOnce() -> RubyValue) -> Result<RubyValue, Signal> {
        self.settle().map(|()| answer())
    }

    /// Send a `break` on outward, value and all. It belongs to the call the
    /// block was WRITTEN at, which is not always this one: a method that hands
    /// its own block down (`def each(&b) = @a.each_entry(&b)`) ends as well.
    fn settle(&self) -> Result<(), Signal> {
        let broke = self.broke.lock().take();
        match broke {
            Some(v) => Err(Signal::Break(v)),
            None => Ok(()),
        }
    }
}

/// CRuby's `WARN_UNUSED_BLOCK`: a value argument outranks a block.
fn warn_unused_block(args: &[RubyValue], block: &Option<RubyValue>) {
    if !args.is_empty() && block.is_some() {
        crate::builtins::warning::rb_warn("given block not used");
    }
}

/// What `find`'s and `rfind`'s `ifnone` argument answers when nothing matched:
/// anything that responds to `call`.
pub(crate) fn call_ifnone(ifnone: Option<&RubyValue>) -> Result<RubyValue, Signal> {
    match ifnone {
        None | Some(RubyValue::Nil) => Ok(RubyValue::Nil),
        Some(callable) => send_value(callable, Symbol::intern("call"), &[], None),
    }
}

/// An operator NAME for `reduce`/`inject`: a Symbol or a String, exactly
/// the two CRuby accepts (`inject("+")` works). Anything else is CRuby's
/// own TypeError, which names both spellings.
fn operator_name(v: &RubyValue) -> Result<Symbol, Signal> {
    if let RubyValue::Symbol(op) = v {
        return Ok(*op);
    }
    match crate::builtins::convert::check_to_str(v)? {
        Some(RubyValue::Str(s)) => Ok(Symbol::intern(&s.lock().to_utf8_lossy())),
        _ => Err(type_error!(
            "{} is not a symbol nor a string",
            v.inspect_string()
        )),
    }
}

/// The zero-argument rule these methods share. CRuby's own answer for an
/// extra argument, which is what a CALLER controls -- an `expect` in the
/// body is the wrong instrument for one, since a panic cannot unwind out
/// of `extern "C"` and so ends the process.
///
/// `to_set(K)` is looser in CRuby, which reads the argument as the Set class
/// under a deprecation warning. That is recorded rather than copied.
fn reject_args(args: &[RubyValue]) -> Result<(), Signal> {
    check_arity(args.len(), 0, Some(0))
}

/// select/filter (`keep == true`) and reject (`keep == false`): the block
/// sees the raw values; the RESULT array collects the PACKED element
/// (enum.c:483/591 -- `Hash#select` through generic Enumerable returns an
/// Array of `[k, v]` pairs).
pub(crate) fn select(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
    keep: bool,
    method: &'static str,
) -> Result<RubyValue, Signal> {
    reject_args(args)?;
    let blk = UserBlock::new(block_or_enum!(src.recv, method, args, block));
    let test = blk.clone();
    let items = fold_each(
        src,
        Vec::new(),
        move |yielded| {
            let hit = test.call_packed(yielded)?.truthy() == keep;
            Ok(hit.then(|| pack(yielded)))
        },
        |out: &mut Vec<RubyValue>, kept| {
            if let Some(v) = kept {
                out.push(v);
            }
            Ok(())
        },
    )?;
    blk.finish(|| RubyValue::Array(array_new(items)))
}

pub(crate) enum Quantifier {
    Any,
    All,
    None,
    One,
}

/// any?/all?/none?/one? -- blockless tests the PACKED element's
/// truthiness; the block form tests the raw-yield result (enum.c's
/// DEFINE_ENUMFUNCS pair). Empty-collection seeds match CRuby exactly:
/// `[].all?`/`[].none?` are true, `[].any?`/`[].one?` are false. The
/// pattern-arg (`===`) forms are rejected (no case-equality dispatch
/// surface exists here yet).
pub(crate) fn any_all(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
    q: Quantifier,
) -> Result<RubyValue, Signal> {
    check_arity(args.len(), 0, Some(1))?;
    warn_unused_block(args, &block);
    // `any?(pattern)`/... tests `pattern === element` (case equality). A
    // pattern argument takes precedence over a block, matching CRuby.
    let pattern = args.first().cloned();
    let blk = UserBlock::given(block);
    let test_blk = blk.clone();
    let test = move |yielded: &[RubyValue]| -> Result<bool, Signal> {
        if let Some(pat) = &pattern {
            return case_eq(pat, &pack(yielded));
        }
        match &test_blk {
            Some(b) => Ok(b.call(yielded)?.truthy()),
            None => Ok(pack(yielded).truthy()),
        }
    };
    // How many elements passed, stopping as soon as the answer is known.
    let (counts_hits, enough) = match q {
        Quantifier::Any | Quantifier::None => (true, 1),
        Quantifier::All => (false, 1),
        Quantifier::One => (true, 2),
    };
    let hits = fold_each(src, 0u8, test, move |n: &mut u8, passed| {
        if passed == counts_hits {
            *n += 1;
            if *n >= enough {
                return Err(Signal::Break(RubyValue::Nil));
            }
        }
        Ok(())
    })?;
    let answer = match q {
        Quantifier::Any | Quantifier::One => hits == 1,
        Quantifier::None | Quantifier::All => hits == 0,
    };
    match blk {
        Some(b) => b.finish(|| RubyValue::Bool(answer)),
        None => Ok(RubyValue::Bool(answer)),
    }
}

/// min/max: blockless compares via `RubyValue::rb_cmp` (native
/// Int/Float/String fast paths PLUS user-defined `<=>` dispatch,
/// retiring the documented native-only gap); the block form receives
/// `(candidate, current)` and must return a negative/zero/positive Int.
/// First element seeds; empty -> nil. The `n`-smallest/largest forms are
/// rejected (zeo limitation).
pub(crate) fn min_max(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
    want_min: bool,
) -> Result<RubyValue, Signal> {
    // One optional count. Checked here rather than per row, so `Array#min`,
    // `Enumerable#min` and the `max` twins all raise the same way.
    check_arity(args.len(), 0, Some(1))?;
    // `min(n)`/`max(n)`: the n smallest/largest, as an Array. NOT
    // sort-then-truncate -- CRuby quickselects through `nmin_run`, and which
    // of several equal elements survive is decided there.
    if let Some(n_arg) = args.first().filter(|v| !matches!(v, RubyValue::Nil)) {
        let n = &crate::builtins::convert::to_index(n_arg)?;
        if *n < 0 {
            return Err(arg_error!("negative size ({n})"));
        }
        let blk = match &block {
            Some(RubyValue::Proc(p)) => Some(p.clone()),
            _ => None,
        };
        let run = Arc::new(Mutex::new(crate::builtins::sort::Nmin::new(
            *n as usize,
            !want_min,
            move |a: &RubyValue, b: &RubyValue| match &blk {
                // The block's answer is validated like a `<=>` result, and an
                // unusable one names the pair it was handed.
                Some(p) => match crate::value::cmp_int(&p.call(&[a.clone(), b.clone()])?)? {
                    Some(n) => Ok(n as i32),
                    None => Err(crate::value::cmp_error(a, b)),
                },
                None => crate::value::cmp_or_raise(a, b).map(|c| c as i32),
            },
        )));
        let run2 = run.clone();
        for_each(src, move |yielded| {
            let e = pack(yielded);
            run2.lock().push(e.clone(), e)?;
            Ok(RubyValue::Nil)
        })?;
        let items = Arc::into_inner(run)
            .expect("the walk's handle is dropped")
            .into_inner()
            .finish()?;
        return Ok(RubyValue::Array(array_new(items)));
    }
    let user = UserBlock::given(block);
    let blk = user.clone();
    let best: Arc<Mutex<Option<RubyValue>>> = Arc::new(Mutex::new(None));
    let best2 = best.clone();
    for_each(src, move |yielded| {
        let elem = pack(yielded);
        let mut b = best2.lock();
        let replace = match &*b {
            None => true,
            Some(current) => {
                let ord = match &blk {
                    Some(cmp) => {
                        let current = current.clone();
                        drop(b);
                        let r = cmp.call(&[elem.clone(), current.clone()])?;
                        b = best2.lock();
                        match crate::value::cmp_int(&r)? {
                            Some(n) => n,
                            None => return Err(crate::value::cmp_error(&elem, &current)),
                        }
                    }
                    None => crate::value::cmp_or_raise(&elem, b.as_ref().expect("checked Some"))?,
                };
                if want_min { ord < 0 } else { ord > 0 }
            }
        };
        if replace {
            *b = Some(elem);
        }
        Ok(RubyValue::Nil)
    })?;
    let result = best.lock().take().unwrap_or(RubyValue::Nil);
    match user {
        Some(b) => b.finish(|| result),
        None => Ok(result),
    }
}

/// The receiver's packed elements, all of them -- for the methods that cannot
/// answer before the source ends anyway.
fn collect_packed(src: Src<'_>) -> Result<Vec<RubyValue>, Signal> {
    fold_each(
        src,
        Vec::new(),
        |yielded| Ok(pack(yielded)),
        |out: &mut Vec<RubyValue>, v| {
            out.push(v);
            Ok(())
        },
    )
}

fn min_max_by(
    recv: &RubyValue,
    args: &[RubyValue],
    block: Option<RubyValue>,
    min: bool,
) -> Result<RubyValue, Signal> {
    let name = if min { "min_by" } else { "max_by" };
    check_arity(args.len(), 0, Some(1))?;
    let blk = UserBlock::new(block_or_enum!(recv, name, args, block));
    // Optional count `n`: the n smallest (min_by, ascending) / largest (max_by,
    // descending) elements by key, as an Array. A negative count raises
    // ArgumentError; no count answers the single best element.
    let count = match args.first() {
        None | Some(RubyValue::Nil) => None,
        Some(v) => {
            let n = crate::builtins::convert::to_index(v)?;
            if n < 0 {
                return Err(arg_error!("negative size ({n})"));
            }
            Some(n as usize)
        }
    };
    let keyed = blk.clone();
    let key_of = move |yielded: &[RubyValue]| Ok((keyed.call_packed(yielded)?, pack(yielded)));

    // NOT sort-then-take: CRuby quickselects through `nmin_run`, and WHICH of
    // several equal keys survive is decided there rather than by the order
    // they arrived in.
    if let Some(n) = count {
        let run = crate::builtins::sort::Nmin::new(n, !min, |a: &RubyValue, b: &RubyValue| {
            crate::value::cmp_or_raise(a, b).map(|c| c as i32)
        });
        let run = fold_each(Src::sending(recv), run, key_of, |run, (key, e)| {
            run.push(key, e)
        })?;
        let items = run.finish()?;
        return blk.finish(|| RubyValue::Array(array_new(items)));
    }

    let best = fold_each(
        Src::sending(recv),
        None,
        key_of,
        move |best: &mut Option<(RubyValue, RubyValue)>, (key, e)| {
            let better = match &best {
                None => true,
                // An incomparable pair RAISES here, naming both operands.
                Some((bk, _)) => {
                    let c = crate::value::cmp_or_raise(&key, bk)?;
                    if min { c < 0 } else { c > 0 }
                }
            };
            if better {
                *best = Some((key, e));
            }
            Ok(())
        },
    )?;
    blk.finish(|| best.map_or(RubyValue::Nil, |(_, e)| e))
}

pub(crate) fn slice_size(args: &[RubyValue], method: &str) -> Result<usize, Signal> {
    // Exactly one, both directions: a surplus argument was ignored, so
    // `each_slice(1, 2)` sliced by 1 where ruby raises.
    check_arity(args.len(), 1, Some(1))?;
    // Through the conversion protocol, not a panic: a non-Integer here is
    // ruby's ordinary `no implicit conversion` TypeError, and anything with a
    // `to_int` is accepted.
    let n = &crate::builtins::convert::to_index(
        args.first()
            .ok_or_else(|| crate::builtins::arity_err(0, 1, Some(1)))?,
    )?;
    if *n < 1 {
        // CRuby names it differently per method: `each_slice` says "invalid
        // slice size", `each_cons` (and the rest) just "invalid size".
        let msg = if method == "each_slice" {
            "invalid slice size"
        } else {
            "invalid size"
        };
        return Err(crate::builtins::arg_error!("{}", msg.to_string()));
    }
    Ok(*n as usize)
}

pub(crate) fn take_drop(src: Src<'_>, args: &[RubyValue], take: bool) -> Result<RubyValue, Signal> {
    check_arity(args.len(), 1, Some(1))?;
    let n = &crate::builtins::convert::to_index(&args[0])?;
    if *n < 0 {
        // CRuby names the actual method: `drop(-1)` says "drop", not "take".
        let verb = if take { "take" } else { "drop" };
        return Err(arg_error!("attempt to {verb} negative size"));
    }
    if take {
        // Early termination once n elements are in (CRuby's take_i breaks
        // via rb_iter_break) -- what makes `take` on an INFINITE
        // Enumerator.new generator terminate.
        let cap = *n as usize;
        if cap == 0 {
            return Ok(RubyValue::Array(array_new(Vec::new())));
        }
        let out: Arc<Mutex<Vec<RubyValue>>> = Arc::new(Mutex::new(Vec::new()));
        let out2 = out.clone();
        for_each(src, move |yielded| {
            let mut o = out2.lock();
            o.push(pack(yielded));
            if o.len() >= cap {
                return Err(Signal::Break(RubyValue::Nil));
            }
            Ok(RubyValue::Nil)
        })?;
        let items = std::mem::take(&mut *out.lock());
        return Ok(RubyValue::Array(array_new(items)));
    }
    let items = collect_packed(src)?;
    let n = (*n as usize).min(items.len());
    Ok(RubyValue::Array(array_new(items[n..].to_vec())))
}

/// `take_while`: the leading run of elements the block accepts.
///
/// Streams, and stops the source at the first falsey result (`rb_iter_break`,
/// the same shape as [`find_own`]) -- which is what lets it answer over an
/// ENDLESS source. Collecting first and scanning afterwards, as this used to,
/// cannot: `(1..).take_while { |x| x < 4 }` never reaches the scan.
///
/// The predicate runs through a [`UserBlock`], so a `break`
/// inside the USER's block is stashed and returned as the whole call's value
/// instead of being mistaken for the internal stop.
pub(crate) fn take_while_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    reject_args(args)?;
    let blk = UserBlock::new(block_or_enum!(src.recv, "take_while", args, block));
    let test = blk.clone();
    let items = fold_each(
        src,
        Vec::new(),
        move |yielded| {
            if test.call(yielded)?.truthy() {
                Ok(pack(yielded))
            } else {
                Err(Signal::Break(RubyValue::Nil))
            }
        },
        |out: &mut Vec<RubyValue>, v| {
            out.push(v);
            Ok(())
        },
    )?;
    blk.finish(|| RubyValue::Array(array_new(items)))
}

/// `drop_while`: everything AFTER the leading run the block accepts.
///
/// Stays eager, and must: the answer is the tail, so there is nothing to
/// return until the source is exhausted. CRuby's `drop_while` does not
/// terminate on an infinite source either, so this is parity, not debt.
/// Once the boundary is found the predicate stops being called -- `keeping`
/// latches -- matching CRuby, which stops testing after the first falsey.
pub(crate) fn drop_while_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    reject_args(args)?;
    let blk = UserBlock::new(block_or_enum!(src.recv, "drop_while", args, block));
    let test = blk.clone();
    let dropping = std::sync::atomic::AtomicBool::new(true);
    let items = fold_each(
        src,
        Vec::new(),
        move |yielded| {
            use std::sync::atomic::Ordering::Relaxed;
            if dropping.load(Relaxed) && test.call_packed(yielded)?.truthy() {
                return Ok(None);
            }
            dropping.store(false, Relaxed);
            Ok(Some(pack(yielded)))
        },
        |out: &mut Vec<RubyValue>, kept| {
            out.extend(kept);
            Ok(())
        },
    )?;
    blk.finish(|| RubyValue::Array(array_new(items)))
}

/// The shared back half of every `to_h` (Enumerable's, `Array`'s and
/// `Hash`'s rows all route here): each element must BE a two-element Array,
/// or -- with a block -- must be MAPPED to one by it. The block receives the
/// RAW yielded values (`rb_yield_values2`: `{a: 1}.to_h { |pair| }` sees
/// just the key, while `{ |k, v| }` sees both), so a Hash's pair-shaped
/// element and an Array's array-shaped element behave exactly as in CRuby.
pub(crate) fn to_h_pairs<'a>(
    elements: impl Iterator<Item = (&'a [RubyValue], &'a RubyValue)>,
    block: &Option<RubyValue>,
) -> Result<Vec<(RubyValue, RubyValue)>, Signal> {
    let mut pairs = Vec::new();
    for (raw, packed) in elements {
        let e = match block {
            Some(RubyValue::Proc(p)) => p.call(raw)?,
            _ => packed.clone(),
        };
        pairs.push(to_h_pair(&e, None)?);
    }
    Ok(pairs)
}

/// `Array#to_h`'s pairs: the same rule over a live view of the receiver.
pub(crate) fn to_h_pairs_live(
    arr: &crate::RArray,
    block: &Option<RubyValue>,
) -> Result<Vec<(RubyValue, RubyValue)>, Signal> {
    let mut pairs = Vec::new();
    let mut i = 0usize;
    while let Some(e) = { arr.lock().get(i).cloned() } {
        let e = match block {
            Some(RubyValue::Proc(p)) => p.call(std::slice::from_ref(&e))?,
            _ => e,
        };
        pairs.push(to_h_pair(&e, Some(i))?);
        i += 1;
    }
    Ok(pairs)
}

/// One `[key, value]` element, through `to_ary`. Array's own `to_h` says which
/// element was wrong (`at`); every other goes through `rb_hash_set_pair`,
/// which does not know.
fn to_h_pair(e: &RubyValue, at: Option<usize>) -> Result<(RubyValue, RubyValue), Signal> {
    let Some(RubyValue::Array(pair)) = crate::builtins::convert::check_to_ary(e)? else {
        let class = crate::builtins::class_name_of(e);
        return Err(match at {
            Some(i) => type_error!("wrong element type {class} at {i} (expected array)"),
            None => type_error!("wrong element type {class} (expected array)"),
        });
    };
    let pair = pair.lock();
    match (&**pair, at) {
        ([k, v], _) => Ok((k.clone(), v.clone())),
        (other, Some(i)) => Err(arg_error!(
            "wrong array length at {i} (expected 2, was {})",
            other.len()
        )),
        (other, None) => Err(arg_error!(
            "element has wrong array length (expected 2, was {})",
            other.len()
        )),
    }
}

/// `pattern === value`, dispatched -- the test `grep`/`slice_before`/
/// `slice_after`'s argument forms are defined in terms of. Sent rather
/// than matched on: `===` means something different for a Range (cover?),
/// a Module (is_a?), a Regexp (match?), a Proc (call) and a plain value
/// (==), and every one of those already has its own row. A user class's
/// own `def ===` works for free for the same reason.
fn case_eq(pattern: &RubyValue, value: &RubyValue) -> Result<bool, Signal> {
    Ok(send_value(
        pattern,
        crate::symbol::wk::case_eq(),
        std::slice::from_ref(value),
        None,
    )?
    .truthy())
}

/// `grep(pattern)` / `grep(pattern) { |e| ... }` and their `grep_v`
/// negations: select the elements the pattern `===` matches (or doesn't),
/// mapping each through the block first if one is given.
fn grep(
    recv: &RubyValue,
    args: &[RubyValue],
    block: Option<RubyValue>,
    keep: bool,
) -> Result<RubyValue, Signal> {
    check_arity(args.len(), 1, Some(1))?;
    let pattern = args[0].clone();
    let blk = UserBlock::given(block);
    let map = blk.clone();
    let items = fold_each(
        Src::sending(recv),
        Vec::new(),
        move |yielded| {
            let e = pack(yielded);
            if case_eq(&pattern, &e)? != keep {
                return Ok(None);
            }
            Ok(Some(match &map {
                Some(b) => b.call_packed(yielded)?,
                None => e,
            }))
        },
        |out: &mut Vec<RubyValue>, kept| {
            out.extend(kept);
            Ok(())
        },
    )?;
    let answer = RubyValue::Array(array_new(items));
    match blk {
        Some(b) => b.finish(|| answer),
        None => Ok(answer),
    }
}

/// A Generator-backed Enumerator whose elements `walk` works out, one at a
/// time, as they are asked for -- the shape `chunk`, `slice_when`,
/// `chunk_while`, `slice_before` and `slice_after` all answer. Nothing is read
/// from the receiver until then, so an endless source is fine.
fn generating(
    recv: &RubyValue,
    walk: impl Fn(Src<'_>, &UserBlock) -> Result<(), Signal> + Send + Sync + 'static,
) -> RubyValue {
    let recv = recv.clone();
    crate::builtins::enumerator::generator_by(RProc::new(move |a: &[RubyValue]| {
        if let Some(RubyValue::Yielder(y)) = a.first() {
            walk(Src::sending(&recv), &UserBlock::new(y.clone()))?;
        }
        Ok(RubyValue::Nil)
    }))
}

/// Where a slice ends, as judged on each element.
#[derive(Clone, Copy, PartialEq)]
enum Cut {
    /// The element starts a new slice.
    Before,
    /// The element is the last of its slice.
    After,
    Nowhere,
}

/// Slices of consecutive elements, cut where `judge` -- given the element
/// before, if any, and the element -- says.
fn sliced(
    recv: &RubyValue,
    judge: impl Fn(Option<&RubyValue>, &RubyValue) -> Result<Cut, Signal> + Send + Sync + 'static,
) -> RubyValue {
    let judge = Arc::new(judge);
    generating(recv, move |src, out| {
        let run: Arc<Mutex<Vec<RubyValue>>> = Arc::default();
        let (cur, judge, emit) = (run.clone(), judge.clone(), out.clone());
        let slice = |items| RubyValue::Array(array_new(items));
        for_each(src, move |yielded| {
            let e = pack(yielded);
            let prev = cur.lock().last().cloned();
            let cut = judge(prev.as_ref(), &e)?;
            if cut == Cut::Before && prev.is_some() {
                let done = std::mem::take(&mut *cur.lock());
                emit.call(&[slice(done)])?;
            }
            cur.lock().push(e);
            if cut == Cut::After {
                let done = std::mem::take(&mut *cur.lock());
                emit.call(&[slice(done)])?;
            }
            Ok(RubyValue::Nil)
        })?;
        out.settle()?;
        let rest = std::mem::take(&mut *run.lock());
        if !rest.is_empty() {
            out.call(&[slice(rest)])
                .or_else(|sig| out.settle().and(Err(sig)))?;
        }
        Ok(())
    })
}

/// `chunk`'s runs: consecutive elements whose block keys are `==`, as
/// `[key, elements]`. A `nil` or `:_separator` key drops its element and ends
/// the run; `:_alone` gives its element a run of one; every other `_` symbol
/// is reserved.
fn chunked(recv: &RubyValue, categorize: RProc) -> RubyValue {
    type Run = Option<(RubyValue, Vec<RubyValue>)>;
    fn chunk_of((key, items): (RubyValue, Vec<RubyValue>)) -> RubyValue {
        RubyValue::Array(array_new(vec![key, RubyValue::Array(array_new(items))]))
    }
    generating(recv, move |src, out| {
        let run: Arc<Mutex<Run>> = Arc::default();
        let (cur, categorize, emit) = (run.clone(), categorize.clone(), out.clone());
        for_each(src, move |yielded| {
            let e = pack(yielded);
            let key = categorize.call(std::slice::from_ref(&e))?;
            let reserved = match &key {
                RubyValue::Symbol(s) => Some(s.name()).filter(|n| n.starts_with('_')),
                _ => None,
            };
            let flush = || {
                let done = cur.lock().take();
                match done {
                    Some(done) => emit.call(&[chunk_of(done)]),
                    None => Ok(RubyValue::Nil),
                }
            };
            match reserved.as_deref() {
                Some("_alone") => {
                    flush()?;
                    return emit.call(&[chunk_of((key, vec![e]))]);
                }
                Some("_separator") => return flush(),
                Some(_) => {
                    return Err(crate::builtins::runtime_error!(
                        "symbols beginning with an underscore are reserved"
                    ));
                }
                None if key.is_nil() => return flush(),
                None => {}
            }
            let prev = cur.lock().as_ref().map(|(k, _)| k.clone());
            let same = match &prev {
                Some(k) => crate::builtins::basic_object::rb_equal(k, &key)?,
                None => false,
            };
            if !same {
                flush()?;
            }
            cur.lock()
                .get_or_insert_with(|| (key, Vec::new()))
                .1
                .push(e);
            Ok(RubyValue::Nil)
        })?;
        out.settle()?;
        let rest = run.lock().take();
        if let Some(rest) = rest {
            out.call(&[chunk_of(rest)])
                .or_else(|sig| out.settle().and(Err(sig)))?;
        }
        Ok(())
    })
}

/// `chunk_while { |a, b| ... }` and `slice_when { |a, b| ... }` -- exact
/// negations of each other: both walk adjacent PAIRS and cut between them,
/// `chunk_while` when the block is FALSE ("keep them together while true"),
/// `slice_when` when it is TRUE ("start a new slice when true"). One
/// implementation with a flipped test, since that is genuinely all the
/// difference is.
///
/// An empty receiver answers `[]`, and a one-element one `[[x]]` -- the
/// block never runs in either case (there is no adjacent pair).
fn chunk_while(
    recv: &RubyValue,
    args: &[RubyValue],
    block: Option<RubyValue>,
    cut_on: bool,
) -> Result<RubyValue, Signal> {
    reject_args(args)?;
    // NOT blockless-returns-Enumerator: both reach `rb_block_proc` before they
    // build anything, so a missing block is an ArgumentError rather than an
    // enumerator over a predicate that does not exist.
    let Some(RubyValue::Proc(blk)) = block else {
        return Err(no_block_for_proc());
    };
    Ok(sliced(recv, move |prev, e| {
        let Some(prev) = prev else {
            return Ok(Cut::Nowhere);
        };
        let hit = blk.call(&[prev.clone(), e.clone()])?.truthy() == cut_on;
        Ok(if hit { Cut::Before } else { Cut::Nowhere })
    }))
}

fn no_block_for_proc() -> Signal {
    arg_error!("tried to create Proc object without a block")
}

/// `slice_before` / `slice_after`, in both their block and pattern-argument
/// forms. `before` cuts so the matching element STARTS the next slice;
/// `after` cuts so it ENDS the current one.
fn slice_before_after(
    recv: &RubyValue,
    args: &[RubyValue],
    block: Option<RubyValue>,
    before: bool,
) -> Result<RubyValue, Signal> {
    let on_hit = if before { Cut::Before } else { Cut::After };
    // Exactly one of a pattern argument or a block, real Ruby's own rule.
    let cut = move |hit: bool| if hit { on_hit } else { Cut::Nowhere };
    match (args, block) {
        // CRuby's own two answers: a count it cannot bind, and the pair
        // it refuses by name.
        ([_], Some(_)) if before => Err(crate::builtins::arg_error!(
            "wrong number of arguments (given 1, expected 0)"
        )),
        ([_], Some(_)) => Err(arg_error!("both pattern and block are given")),
        ([pattern], None) => {
            let pattern = pattern.clone();
            Ok(sliced(recv, move |_, e| Ok(cut(case_eq(&pattern, e)?))))
        }
        ([], Some(RubyValue::Proc(p))) => Ok(sliced(recv, move |_, e| {
            Ok(cut(p.call(std::slice::from_ref(e))?.truthy()))
        })),
        (_, Some(_)) => Err(arity_err(args.len(), 0, Some(0))),
        _ => Err(arity_err(args.len(), 1, Some(1))),
    }
}

// The Enumerable method table. Arity annotations (`[n]` = Method#arity
// metadata, unannotated = -1/variadic) are oracle-derived:
// `Enumerable.instance_method(name).arity`. Shared implementations
// (select/reject, the any? family, min/max, take/drop, ...) live in the
// discriminator-parameter fns above; their rows are thin `enum_*`
// forwarders. Everything else is defined directly in its row.
/// `Enumerable#to_a` as a plain fn: drive `#each` and collect. Shared by the
/// `to_a`/`entries` rows and by the sort/uniq/group rows that need the whole
/// materialized sequence internally (they can't call the mangled row fn).
fn collect_to_a(src: Src<'_>) -> Result<RubyValue, Signal> {
    Ok(RubyValue::Array(array_new(collect_packed(src)?)))
}

/// `sort_by`'s sorted elements, shared with `Array#sort_by!`.
pub(crate) fn sort_by_own(src: Src<'_>, block: &RProc) -> Result<Vec<RubyValue>, Signal> {
    let blk = UserBlock::new(block.clone());
    let keyed = blk.clone();
    // Decorate-sort-undecorate, keys ordered by rb_cmp. `sort_by_i` watches
    // the keys go by and picks the sort from what it saw, so the bits are
    // collected here, one key at a time, the same way.
    let (mut decorated, uniform) = fold_each(
        src,
        (Vec::new(), 0b111u8),
        move |yielded| Ok((keyed.call_packed(yielded)?, pack(yielded))),
        |(out, uniform): &mut (Vec<(RubyValue, RubyValue)>, u8), pair| {
            *uniform &= crate::builtins::sort::uniform_bits(&pair.0);
            out.push(pair);
            Ok(())
        },
    )?;
    blk.settle()?;
    if uniform != 0 {
        crate::builtins::sort::uniform_intro_sort(&mut decorated)?;
    } else {
        // The OPERANDS are load-bearing: CRuby's `sort_by_cmp` names the
        // pair it was handed, and reaching it through the same `ruby_qsort`
        // call order is what makes `comparison of Float with NaN failed` name
        // the same two values ruby does.
        let mut failed: Option<Signal> = None;
        crate::builtins::sort::ruby_qsort(&mut decorated, |a, b| {
            if failed.is_some() {
                return std::cmp::Ordering::Equal;
            }
            match crate::value::cmp_or_raise(&a.0, &b.0) {
                Ok(c) => c.cmp(&0),
                Err(sig) => {
                    failed = Some(sig);
                    std::cmp::Ordering::Equal
                }
            }
        });
        if let Some(sig) = failed {
            return Err(sig);
        }
    }
    Ok(decorated.into_iter().map(|(_, e)| e).collect())
}

/// `Enumerable#sum`'s accumulator -- CRuby's numeric ladder minus the
/// Rational leg: pure-Int accumulation, switching to Kahan-Babuska
/// compensated f64 summation on the first Float (enum.c:4659-4710's
/// algorithm), and to generic `+` dispatch on the first non-numeric
/// (sticking there). Public because the fused inline `sum` loop
/// (`codegen`'s typed-iterator splices) accumulates through the very same
/// type -- one definition of the arithmetic.
pub enum SumAcc {
    Int(i64),
    Float { sum: f64, compensation: f64 },
    Generic(RubyValue),
}

/// A bignum or a Rational as the `f64` ruby's compensated `sum` adds.
fn exact_to_f64(v: &RubyValue) -> Option<f64> {
    match v {
        RubyValue::BigInt(_) | RubyValue::Rational(_) => {
            Some(crate::builtins::numeric::num_to_f64_unchecked(v))
        }
        _ => None,
    }
}

impl SumAcc {
    pub fn new(init: RubyValue) -> SumAcc {
        match init {
            RubyValue::Int(n) => SumAcc::Int(n),
            RubyValue::Float(f) => SumAcc::Float {
                sum: f,
                compensation: 0.0,
            },
            other => SumAcc::Generic(other),
        }
    }
    // Not `std::ops::Add`: this add is fallible (a `Generic` leg dispatches
    // a user `+`) and consumes self by design.
    #[expect(
        clippy::should_implement_trait,
        reason = "this add is fallible and consumes self"
    )]
    pub fn add(self, v: RubyValue) -> Result<SumAcc, Signal> {
        // An exact total becomes a Float the moment one is added, and the
        // compensated loop takes over with that Float as its first addend.
        if matches!(v, RubyValue::Float(_)) {
            let exact = match &self {
                SumAcc::Int(a) => Some(*a as f64),
                SumAcc::Generic(a) => exact_to_f64(a),
                SumAcc::Float { .. } => None,
            };
            if let Some(sum) = exact {
                let from = SumAcc::Float {
                    sum,
                    compensation: 0.0,
                };
                return from.add(v);
            }
        }
        Ok(match (self, v) {
            (SumAcc::Int(a), RubyValue::Int(b)) => match a.checked_add(b) {
                Some(n) => SumAcc::Int(n),
                // Bignum promotion, through the same `+` every other
                // overflow takes -- the accumulator just stops being the
                // fast i64 lane from here on.
                None => SumAcc::Generic(send_value(
                    &RubyValue::Int(a),
                    crate::symbol::wk::plus(),
                    &[RubyValue::Int(b)],
                    None,
                )?),
            },
            (SumAcc::Float { sum, compensation }, v) => {
                let x = match &v {
                    RubyValue::Int(i) => *i as f64,
                    RubyValue::Float(f) => *f,
                    other => match exact_to_f64(other) {
                        Some(x) => x,
                        None => {
                            return Ok(SumAcc::Generic(send_value(
                                &RubyValue::Float(sum),
                                crate::symbol::wk::plus(),
                                &[v],
                                None,
                            )?));
                        }
                    },
                };
                // NaN sticks, and so does an infinity until it meets NaN or
                // its opposite; the compensation is meaningless for either.
                if sum.is_nan() || x.is_nan() || sum.is_infinite() || x.is_infinite() {
                    return Ok(SumAcc::Float {
                        sum: sum + x,
                        compensation: 0.0,
                    });
                }
                // Kahan-Babuska: t = sum + x, compensating with
                // whichever operand lost precision.
                let t = sum + x;
                let compensation = if sum.abs() >= x.abs() {
                    compensation + ((sum - t) + x)
                } else {
                    compensation + ((x - t) + sum)
                };
                SumAcc::Float {
                    sum: t,
                    compensation,
                }
            }
            (SumAcc::Int(a), other) => SumAcc::Generic(send_value(
                &RubyValue::Int(a),
                crate::symbol::wk::plus(),
                &[other],
                None,
            )?),
            (SumAcc::Generic(a), other) => {
                SumAcc::Generic(send_value(&a, crate::symbol::wk::plus(), &[other], None)?)
            }
        })
    }
    pub fn finish(self) -> RubyValue {
        match self {
            SumAcc::Int(n) => RubyValue::Int(n),
            SumAcc::Float { sum, compensation } => RubyValue::Float(sum + compensation),
            SumAcc::Generic(v) => v,
        }
    }
}

pub(crate) fn map_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
    method: &'static str,
) -> Result<RubyValue, Signal> {
    reject_args(args)?;
    let blk = UserBlock::new(block_or_enum!(src.recv, method, args, block));
    let map = blk.clone();
    let items = fold_each(
        src,
        Vec::new(),
        move |yielded| map.call(yielded),
        |out: &mut Vec<RubyValue>, v| {
            out.push(v);
            Ok(())
        },
    )?;
    blk.finish(|| RubyValue::Array(array_new(items)))
}

pub(crate) fn count_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    // One `absorb` for all three arms: they differ only in what DECIDES that
    // an element counts, which is `compute`'s job.
    let bump = |n: &mut i64, hit: bool| {
        if hit {
            *n += 1;
        }
        Ok(())
    };
    check_arity(args.len(), 0, Some(1))?;
    warn_unused_block(args, &block);
    if let Some(item) = args.first().cloned() {
        let n = fold_each(
            src,
            0i64,
            move |yielded| crate::builtins::basic_object::rb_equal(&pack(yielded), &item),
            bump,
        )?;
        return Ok(RubyValue::Int(n));
    }
    let Some(blk) = UserBlock::given(block) else {
        return Ok(RubyValue::Int(fold_each(src, 0i64, |_| Ok(true), bump)?));
    };
    let test = blk.clone();
    let n = fold_each(
        src,
        0i64,
        move |yielded| Ok(test.call(yielded)?.truthy()),
        bump,
    )?;
    blk.finish(|| RubyValue::Int(n))
}

pub(crate) fn find_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
    method: &'static str,
) -> Result<RubyValue, Signal> {
    check_arity(args.len(), 0, Some(1))?;
    let blk = UserBlock::new(block_or_enum!(src.recv, method, args, block));
    let hit: Arc<Mutex<Option<RubyValue>>> = Arc::new(Mutex::new(None));
    let (hit2, test) = (hit.clone(), blk.clone());
    for_each(src, move |yielded| {
        if test.call_packed(yielded)?.truthy() {
            *hit2.lock() = Some(pack(yielded));
            return Err(Signal::Break(RubyValue::Nil));
        }
        Ok(RubyValue::Nil)
    })?;
    blk.settle()?;
    let found = hit.lock().take();
    match found {
        Some(v) => Ok(v),
        None => call_ifnone(args.first()),
    }
}

pub(crate) fn sum_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let init = match args.len() {
        0 => RubyValue::Int(0),
        1 => args[0].clone(),
        n => return Err(arity_err(n, 0, Some(1))),
    };
    let user = UserBlock::given(block);
    let blk = user.clone();
    let acc = fold_each(
        src,
        Some(SumAcc::new(init)),
        move |yielded| {
            let elem = pack(yielded);
            match &blk {
                Some(b) => b.call(&[elem]),
                None => Ok(elem),
            }
        },
        // `SumAcc::add` consumes `self`, so the value still has to be taken
        // out and put back -- a move through a local, not two lock
        // acquisitions per element.
        |acc: &mut Option<SumAcc>, elem| {
            let current = acc.take().expect("accumulator always present");
            *acc = Some(current.add(elem)?);
            Ok(())
        },
    )?;
    if let Some(b) = user {
        b.settle()?;
    }
    Ok(acc.expect("accumulator always present").finish())
}

pub(crate) fn minmax_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    reject_args(args)?;
    let blk = UserBlock::given(block);
    let state: Arc<Mutex<MinMax>> = Arc::new(Mutex::new(MinMax::default()));
    let (st, cmp_blk) = (state.clone(), blk.clone());
    for_each(src, move |yielded| {
        let elem = pack(yielded);
        let Some(prev) = st.lock().last.take() else {
            st.lock().last = Some(elem);
            return Ok(RubyValue::Nil);
        };
        // ONE comparison sorts the pair, and the two updates below then know
        // which half can lower the min and which can raise the max. Two
        // independent passes asked the block about every element twice.
        let (lo, hi) = if mm_cmp(&cmp_blk, &prev, &elem)? > 0 {
            (elem, prev)
        } else {
            (prev, elem)
        };
        mm_absorb(&st, &cmp_blk, lo, hi)?;
        Ok(RubyValue::Nil)
    })?;
    if let Some(b) = &blk {
        b.settle()?;
    }
    // An odd-length source leaves one element unpaired; it is its own pair.
    let leftover = state.lock().last.take();
    if let Some(v) = leftover {
        mm_absorb(&state, &blk, v.clone(), v)
            .or_else(|sig| blk.as_ref().map_or(Ok(()), UserBlock::settle).and(Err(sig)))?;
    }
    let s = state.lock();
    Ok(RubyValue::Array(array_new(vec![
        s.min.clone().unwrap_or(RubyValue::Nil),
        s.max.clone().unwrap_or(RubyValue::Nil),
    ])))
}

/// [`minmax_own`]'s accumulator. `last` holds the element waiting for a
/// partner -- CRuby's `minmax_i` buffers in PAIRS, which is what makes the
/// whole thing one pass over the source and 3n/2 comparisons rather than 2n.
#[derive(Default)]
struct MinMax {
    last: Option<RubyValue>,
    min: Option<RubyValue>,
    max: Option<RubyValue>,
}

/// One comparison, spelled as CRuby spells it: the CANDIDATE is the block's
/// first argument. A block that records its arguments sees exactly the pairs
/// `Enumerable#minmax` passes.
fn mm_cmp(blk: &Option<UserBlock>, a: &RubyValue, b: &RubyValue) -> Result<i64, Signal> {
    match blk {
        Some(cmp) => {
            let r = cmp.call(&[a.clone(), b.clone()])?;
            match crate::value::cmp_int(&r)? {
                Some(n) => Ok(n),
                None => Err(crate::value::cmp_error(a, b)),
            }
        }
        None => crate::value::cmp_or_raise(a, b),
    }
}

/// Fold one already-ordered pair (`lo <= hi`) into the running min and max.
/// The very first pair installs both and compares nothing, which is why
/// `[7].minmax` calls the block zero times.
///
/// The lock is released across each comparison: the block is arbitrary Ruby
/// and may re-enter the driver, exactly as `min_max` allows.
fn mm_absorb(
    st: &Arc<Mutex<MinMax>>,
    blk: &Option<UserBlock>,
    lo: RubyValue,
    hi: RubyValue,
) -> Result<(), Signal> {
    let (cur_min, cur_max) = {
        let s = st.lock();
        (s.min.clone(), s.max.clone())
    };
    let (Some(cur_min), Some(cur_max)) = (cur_min, cur_max) else {
        let mut s = st.lock();
        s.min = Some(lo);
        s.max = Some(hi);
        return Ok(());
    };
    let lowers = mm_cmp(blk, &lo, &cur_min)? < 0;
    let raises = mm_cmp(blk, &hi, &cur_max)? > 0;
    let mut s = st.lock();
    if lowers {
        s.min = Some(lo);
    }
    if raises {
        s.max = Some(hi);
    }
    Ok(())
}

pub(crate) fn reverse_each_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let blk = block_or_enum!(src.recv, "reverse_each", args, block);
    let items = collect_packed(Src { args, ..src })?;
    for e in items.iter().rev() {
        blk.call(std::slice::from_ref(e))?;
    }
    Ok(src.recv.clone())
}

/// `zip`'s view of an argument that is not an Array: an enumerator over its
/// `each`, read from outside.
fn external_each(v: &RubyValue) -> Result<RubyValue, Signal> {
    let each = crate::symbol::wk::each();
    if !crate::dispatch::responds_to_value(v, each, false) {
        return Err(type_error!(
            "wrong argument type {} (must respond to :each)",
            crate::builtins::class_name_of(v)
        ));
    }
    Ok(crate::builtins::enumerator::enumerator_for(v, "each", &[]))
}

pub(crate) fn to_set_own(
    src: Src<'_>,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    reject_args(args)?;
    let RubyValue::Array(all) = collect_to_a(src)? else {
        unreachable!("to_a always answers an Array")
    };
    let items = all.lock().clone();
    // A BLOCK transforms each element on the way in (`Set.new(self, &block)`),
    // so `[3, 4].to_set { |x| x * 2 }` is the set of 6 and 8. It was accepted
    // and dropped, which put the untransformed elements in the set.
    let items: Vec<RubyValue> = match &block {
        Some(RubyValue::Proc(p)) => items
            .into_iter()
            .map(|e| p.call(std::slice::from_ref(&e)))
            .collect::<Result<Vec<_>, Signal>>()?,
        _ => items.to_vec(),
    };
    Ok(crate::builtins::set::set_from(items))
}

ruby_module! {
    Enumerable = zeo_abi::ENUMERABLE_CLASS;

    // map/collect: the user block receives the RAW yielded values
    // (`rb_yield_values2`, enum.c:631-633); results collect into an Array.
    def "map" arity 0 | "collect" arity 0 (recv, *args, &block) {
        map_own(Src::sending(recv), args, block, __RUBY_METHOD)
    }
    def "select" arity 0 | "filter" arity 0 | "find_all" arity 0 (recv, *args, &block) {
        select(Src::sending(recv), args, block, true, __RUBY_METHOD)
    }
    def "reject" arity 0 (recv, *args, &block) {
        select(Src::sending(recv), args, block, false, __RUBY_METHOD)
    }
    def "to_a" | "entries"(recv, *args, &_block) {
        collect_to_a(Src::forwarding(recv, args))
    }
    // `==`-based membership (`rb_equal`, enum.c:2960) with break-on-hit.
    def "include?" | "member?" (recv, needle, &_block) {
        let needle = needle.clone();
        let found = Arc::new(Mutex::new(false));
        let found2 = found.clone();
        for_each(Src::sending(recv), move |yielded| {
            if crate::builtins::basic_object::rb_equal(&pack(yielded), &needle)? {
                *found2.lock() = true;
                return Err(Signal::Break(RubyValue::Nil));
            }
            Ok(RubyValue::Nil)
        })?;
        let result = *found.lock();
        Ok(RubyValue::Bool(result))
    }
    // count: 0-arg counts yields; block form counts truthy raw-yield results;
    // 1-arg counts `==` matches (arg + block: the arg wins, block ignored --
    // CRuby warns "given block not used", enum.c:320). Always iterates
    // (Enumerable#count has no size fast path -- enum.c:302-328).
    def "count"(recv, *args, &block) {
        count_own(Src::sending(recv), args, block)
    }
    def "any?"(recv, *args, &block) {
        any_all(Src::sending(recv), args, block, Quantifier::Any)
    }
    def "all?"(recv, *args, &block) {
        any_all(Src::sending(recv), args, block, Quantifier::All)
    }
    def "none?"(recv, *args, &block) {
        any_all(Src::sending(recv), args, block, Quantifier::None)
    }
    def "one?"(recv, *args, &block) {
        any_all(Src::sending(recv), args, block, Quantifier::One)
    }
    // find/detect: first PACKED element whose raw-yield block result is truthy.
    // The optional `ifnone` callable argument is invoked (with no arguments) only
    // when NO element matches, and its result becomes the answer; a match --
    // including a `nil` element -- ignores it. With no `ifnone` and no match, nil.
    def "find" | "detect"(recv, *args, &block) {
        find_own(Src::sending(recv), args, block, __RUBY_METHOD)
    }
    // first / first(n): break-on-first(-nth) yield; `first(0)` returns `[]`
    // WITHOUT calling `each` at all (enum.c:3585); `first` on empty -> nil.
    def "first"(recv, *args, &_block) {
        match args.len() {
            0 => {
                let hit: Arc<Mutex<Option<RubyValue>>> = Arc::new(Mutex::new(None));
                let hit2 = hit.clone();
                for_each(Src::sending(recv), move |yielded| {
                    *hit2.lock() = Some(pack(yielded));
                    Err(Signal::Break(RubyValue::Nil))
                })?;
                let result = hit.lock().take().unwrap_or(RubyValue::Nil);
                Ok(result)
            }
            1 => {
                let n = crate::builtins::convert::to_index(&args[0])?;
                if n < 0 {
                    // Generic Enumerable#first(n<0) -- an Enumerator (`cycle.first`),
                    // Set, etc. Array and Range override with their own messages
                    // before routing here.
                    return Err(arg_error!("attempt to take negative size"));
                }
                if n == 0 {
                    return Ok(RubyValue::Array(array_new(Vec::new())));
                }
                let out: Arc<Mutex<Vec<RubyValue>>> = Arc::new(Mutex::new(Vec::new()));
                let out2 = out.clone();
                for_each(Src::sending(recv), move |yielded| {
                    let mut o = out2.lock();
                    o.push(pack(yielded));
                    if o.len() as i64 >= n {
                        return Err(Signal::Break(RubyValue::Nil));
                    }
                    Ok(RubyValue::Nil)
                })?;
                let items = std::mem::take(&mut *out.lock());
                Ok(RubyValue::Array(array_new(items)))
            }
            n => return Err(arity_err(n, 0, Some(1))),
        }
    }
    // reduce/inject, all three CRuby forms (enum.c:1046-1096): `{block}`,
    // `(init){block}`, and the operator forms `(:sym)` / `(init, :sym)`
    // (each step `acc = acc.send(op, elem)` -- dispatched through
    // `send_value`, so user-defined operator methods compose). No-init: the
    // first element seeds the accumulator WITHOUT invoking the block; empty
    // with no init -> nil. The block is always called with exactly
    // `(acc, packed_element)`.
    def "reduce" | "inject"(recv, *args, &block) {
        enum Step {
            Block(UserBlock),
            Op(Symbol),
        }
        let (init, step) = match (args.len(), &block) {
            (0, Some(RubyValue::Proc(p))) => (None, Step::Block(UserBlock::new(p.clone()))),
            // One arg + block: the arg is the INIT (CRuby's 2-args+block
            // "block not used" warning case only fires with op present).
            (1, Some(RubyValue::Proc(p))) => (Some(args[0].clone()), Step::Block(UserBlock::new(p.clone()))),
            (1, None) => (None, Step::Op(operator_name(&args[0])?)),
            (2, _) => (Some(args[0].clone()), Step::Op(operator_name(&args[1])?)),
            (n, Some(_)) => return Err(arity_err(n, 0, Some(2))),
            (n, None) => return Err(arity_err(n, 1, Some(2))),
        };
        let acc: Arc<Mutex<Option<RubyValue>>> = Arc::new(Mutex::new(init));
        let acc2 = acc.clone();
        let user = match &step {
            Step::Block(b) => Some(b.clone()),
            Step::Op(_) => None,
        };
        for_each(Src::sending(recv), move |yielded| {
            let elem = pack(yielded);
            let mut a = acc2.lock();
            let next = match a.take() {
                None => elem, // first element seeds, block NOT called
                Some(current) => {
                    // Drop the guard across the user call: the block itself
                    // may (indirectly) re-enter this same accumulator's
                    // Enumerable machinery.
                    drop(a);
                    let next = match &step {
                        // A user `break` in the block propagates as the reduce
                        // value; an operator Symbol step can't break.
                        Step::Block(b) => b.call(&[current, elem])?,
                        Step::Op(op) => send_value(&current, *op, &[elem], None)?,
                    };
                    *acc2.lock() = Some(next);
                    return Ok(RubyValue::Nil);
                }
            };
            *a = Some(next);
            Ok(RubyValue::Nil)
        })?;
        if let Some(b) = user {
            b.settle()?;
        }
        let result = acc.lock().take().unwrap_or(RubyValue::Nil);
        Ok(result)
    }
    // each_with_index: yields `(packed_element, index)` as TWO args
    // (enum.c:2993-3000) and returns the receiver itself, not an array.
    def "each_with_index"(recv, *args, &block) {
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let index = std::sync::atomic::AtomicI64::new(0);
        let each = blk.clone();
        for_each(Src::forwarding(recv, args), move |yielded| {
            let i = index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            each.call(&[pack(yielded), RubyValue::Int(i)])
        })?;
        blk.finish(|| recv.clone())
    }
    // sum(init = 0) { |elem| ... } -- CRuby's numeric ladder minus the
    // Rational leg: pure-Int accumulation, switching to Kahan-Babuska
    // compensated f64 summation on the first Float (enum.c:4659-4710's
    // algorithm), and to generic `+` dispatch on the first non-numeric
    // (sticking there). The optional block is applied to the PACKED element
    // (single argument -- `rb_yield(i)`, enum.c:4712-4746).
    def "sum"(recv, *args, &block) {
        sum_own(Src::sending(recv), args, block)
    }
    def "min"(recv, *args, &block) {
        min_max(Src::sending(recv), args, block, true)
    }
    def "max"(recv, *args, &block) {
        min_max(Src::sending(recv), args, block, false)
    }
    def "sort" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let mut items = collect_packed(Src::sending(recv))?;
        crate::builtins::array::sort_items(&mut items, &block)?;
        Ok(RubyValue::Array(array_new(items)))
    }
    def "sort_by" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = block_or_enum!(recv, args, block);
        Ok(RubyValue::Array(array_new(sort_by_own(Src::sending(recv), &blk)?)))
    }
    def "min_by"(recv, *args, &block) {
        min_max_by(recv, args, block, true)
    }
    def "max_by"(recv, *args, &block) {
        min_max_by(recv, args, block, false)
    }
    def "minmax" arity 0 (recv, *args, &block) {
        minmax_own(Src::sending(recv), args, block)
    }
    def "group_by" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let key_of = blk.clone();
        let groups = fold_each(
            Src::sending(recv),
            crate::hash_new(Vec::new()),
            move |yielded| Ok((key_of.call_packed(yielded)?, pack(yielded))),
            |groups, (key, e)| {
                match crate::hash_get(groups, &key) {
                    RubyValue::Array(a) => a.lock().push(e),
                    _ => {
                        crate::hash_set(groups, key, RubyValue::Array(array_new(vec![e])));
                    }
                }
                Ok(())
            },
        )?;
        blk.finish(|| RubyValue::Hash(groups))
    }
    def "partition" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let test = blk.clone();
        let (yes, no) = fold_each(
            Src::sending(recv),
            (Vec::new(), Vec::new()),
            move |yielded| Ok((test.call_packed(yielded)?.truthy(), pack(yielded))),
            |(yes, no): &mut (Vec<RubyValue>, Vec<RubyValue>), (hit, e)| {
                if hit { yes.push(e) } else { no.push(e) }
                Ok(())
            },
        )?;
        blk.finish(|| {
            RubyValue::Array(array_new(vec![
                RubyValue::Array(array_new(yes)),
                RubyValue::Array(array_new(no)),
            ]))
        })
    }
    def "flat_map" arity 0 | "collect_concat" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let map = blk.clone();
        let items = fold_each(
            Src::sending(recv),
            Vec::new(),
            // ONE level of flattening, of anything that converts to an Array.
            move |yielded| {
                let v = map.call(yielded)?;
                Ok(match crate::builtins::convert::check_to_ary(&v)? {
                    Some(RubyValue::Array(a)) => (Some(a), v),
                    _ => (None, v),
                })
            },
            |out: &mut Vec<RubyValue>, (many, one)| {
                match many {
                    Some(a) => out.extend(a.lock().iter().cloned()),
                    None => out.push(one),
                }
                Ok(())
            },
        )?;
        blk.finish(|| RubyValue::Array(array_new(items)))
    }
    def "filter_map" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let map = blk.clone();
        let items = fold_each(
            Src::sending(recv),
            Vec::new(),
            move |yielded| map.call(yielded),
            |out: &mut Vec<RubyValue>, v| {
                if v.truthy() {
                    out.push(v);
                }
                Ok(())
            },
        )?;
        blk.finish(|| RubyValue::Array(array_new(items)))
    }
    // each_slice / each_cons stream a rolling buffer rather than collecting the
    // whole source and then calling `.chunks`/`.windows` on it. The blockless
    // forms are lazy (`block_or_enum!` returns an Enumerator before any
    // collect), but that Enumerator re-invokes THIS block form, so a
    // collecting body would hang `(1..).each_slice(2).first(2)`.
    def "each_slice" arity 1 (recv, *args, &block) {
        let n = slice_size(args, "each_slice")?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let each = blk.clone();
        let buf: Arc<Mutex<Vec<RubyValue>>> = Arc::new(Mutex::new(Vec::with_capacity(n)));
        let buf2 = buf.clone();
        for_each(Src::sending(recv), move |yielded| {
            // Never hold the buffer across the block call: the block may
            // re-enter this receiver.
            let full = {
                let mut b = buf2.lock();
                b.push(pack(yielded));
                (b.len() >= n).then(|| std::mem::take(&mut *b))
            };
            match full {
                Some(chunk) => each.call(&[RubyValue::Array(array_new(chunk))]),
                None => Ok(RubyValue::Nil),
            }
        })?;
        blk.settle()?;
        // A short final slice still yields (CRuby pads nothing and drops nothing).
        let tail = std::mem::take(&mut *buf.lock());
        if !tail.is_empty() {
            blk.proc_.call(&[RubyValue::Array(array_new(tail))])?;
        }
        // The block form answers the receiver (Ruby 3.1+), not nil.
        Ok(recv.clone())
    }
    def "each_cons" arity 1 (recv, *args, &block) {
        let n = slice_size(args, "each_cons")?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let each = blk.clone();
        let win: Arc<Mutex<Vec<RubyValue>>> = Arc::new(Mutex::new(Vec::with_capacity(n)));
        let win2 = win.clone();
        for_each(Src::sending(recv), move |yielded| {
            // A sliding window: keep the last n, emit once it is full. Cloned
            // out under the lock so the block never sees the live buffer.
            let full = {
                let mut w = win2.lock();
                w.push(pack(yielded));
                if w.len() > n {
                    w.remove(0);
                }
                (w.len() == n).then(|| w.clone())
            };
            match full {
                Some(window) => each.call(&[RubyValue::Array(array_new(window))]),
                None => Ok(RubyValue::Nil),
            }
        })?;
        // Fewer than n elements in total: nothing is ever yielded.
        // The block form answers the receiver (Ruby 3.1+), not nil.
        blk.finish(|| recv.clone())
    }
    def "each_with_object" (recv, memo, &block) {
        let blk = UserBlock::new(block_or_enum!(recv, __args, block));
        let memo = memo.clone();
        // Drive the receiver's own `each` (rather than collect-then-iterate) so
        // the block runs INSIDE that `each` frame: a block-raised exception then
        // shows both the receiver's `each` C-frame and this
        // 'Enumerable#each_with_object' one, exactly as CRuby's backtrace does.
        let _frame = crate::frames::synthetic_c_frame("Enumerable#each_with_object");
        let (memo2, each) = (memo.clone(), blk.clone());
        for_each(Src::sending(recv), move |yielded| {
            each.call(&[pack(yielded), memo2.clone()])
        })?;
        blk.finish(|| memo)
    }
    def "take" arity 1 (recv, *args, &_block) {
        take_drop(Src::sending(recv), args, true)
    }
    def "drop" arity 1 (recv, *args, &_block) {
        take_drop(Src::sending(recv), args, false)
    }
    def "take_while" arity 0 (recv, *args, &block) {
        take_while_own(Src::sending(recv), args, block)
    }
    def "drop_while" arity 0 (recv, *args, &block) {
        drop_while_own(Src::sending(recv), args, block)
    }
    // `find_index(value)` / `find_index { |e| ... }`.
    //
    // Streams and stops at the hit, like `find` -- these two answer the same
    // question and only differ in what they report, so `find` terminating on
    // an endless source while `find_index` collected it first was a bug, not
    // a design. The block form routes through a [`UserBlock`] so a `break` in
    // the user's predicate is not read as the internal stop.
    def "find_index"(recv, *args, &block) {
        check_arity(args.len(), 0, Some(1))?;
        warn_unused_block(args, &block);
        let needle = args.first().cloned();
        let blk = match (&needle, block) {
            (None, block) => Some(UserBlock::new(block_or_enum!(recv, args, block))),
            (Some(_), _) => None,
        };
        let test = blk.clone();
        let found = fold_each(
            Src::sending(recv),
            (0i64, false),
            move |yielded| match (&needle, &test) {
                (Some(needle), _) => {
                    crate::builtins::basic_object::rb_equal(&pack(yielded), needle)
                }
                (None, Some(p)) => Ok(p.call(yielded)?.truthy()),
                (None, None) => Ok(false),
            },
            |(i, found): &mut (i64, bool), hit| {
                if hit {
                    *found = true;
                    return Err(Signal::Break(RubyValue::Nil));
                }
                *i += 1;
                Ok(())
            },
        )?;
        if let Some(b) = blk {
            b.settle()?;
        }
        Ok(match found {
            (i, true) => RubyValue::Int(i),
            _ => RubyValue::Nil,
        })
    }
    def "tally"(recv, *args, &_block) {
        // Before the conversion, or a surplus argument reports the FIRST
        // one's type instead of the count ruby names.
        check_arity(args.len(), 0, Some(1))?;
        // Optional accumulator hash: counts add onto its existing values and the
        // same hash is returned (Enumerable#tally(hash)). No arg -> a fresh
        // hash.
        let counts = match args.first() {
            None => crate::hash_new(Vec::new()),
            Some(v) => {
                let h = crate::builtins::convert::to_rhash(v)?;
                crate::builtins::hash::guard_hash_frozen(&RubyValue::Hash(h.clone()))?;
                h
            }
        };
        let answer = counts.clone();
        for_each(Src::sending(recv), move |yielded| {
            let e = pack(yielded);
            let n = match crate::hash_lookup(&counts, &e) {
                None => RubyValue::Int(1),
                Some(RubyValue::Int(n)) if n < i64::MAX => RubyValue::Int(n + 1),
                Some(n @ (RubyValue::Int(_) | RubyValue::BigInt(_))) => {
                    send_value(&n, crate::symbol::wk::plus(), &[RubyValue::Int(1)], None)?
                }
                Some(other) => {
                    return Err(type_error!(
                        "wrong argument type {} (expected Integer)",
                        crate::builtins::convert_name_of(&other)
                    ));
                }
            };
            crate::hash_set(&counts, e, n);
            Ok(RubyValue::Nil)
        })?;
        Ok(RubyValue::Hash(answer))
    }
    def "uniq" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = UserBlock::given(block);
        let key_of = blk.clone();
        // `eql?`/`hash`, like `Array#uniq` -- not `==`, so `[1.0, 1]` keeps
        // both.
        let (_, items) = fold_each(
            Src::sending(recv),
            (crate::FSet::default(), Vec::new()),
            move |yielded| {
                let e = pack(yielded);
                let key = match &key_of {
                    Some(b) => crate::collections::hash_key(&b.call(yielded)?),
                    None => crate::collections::hash_key(&e),
                };
                Ok((key, e))
            },
            |(seen, out): &mut (crate::FSet<_>, Vec<RubyValue>), (key, e)| {
                if seen.insert(key) {
                    out.push(e);
                }
                Ok(())
            },
        )?;
        if let Some(b) = blk {
            b.settle()?;
        }
        Ok(RubyValue::Array(array_new(items)))
    }
    def "to_h"(recv, *args, &block) {
        let blk = UserBlock::given(block);
        let map = blk.clone();
        let pairs = fold_each(
            Src::forwarding(recv, args),
            Vec::new(),
            move |yielded| match &map {
                Some(b) => to_h_pair(&b.call(yielded)?, None),
                None => to_h_pair(&pack(yielded), None),
            },
            |out: &mut Vec<(RubyValue, RubyValue)>, pair| {
                out.push(pair);
                Ok(())
            },
        )?;
        if let Some(b) = blk {
            b.settle()?;
        }
        Ok(RubyValue::Hash(crate::hash_new(pairs)))
    }
    def "reverse_each"(recv, *args, &block) {
        reverse_each_own(Src::sending(recv), args, block)
    }
    def "grep" arity 1 (recv, *args, &block) {
        grep(recv, args, block, true)
    }
    def "grep_v" arity 1 (recv, *args, &block) {
        grep(recv, args, block, false)
    }
    def "chunk_while" arity 0 (recv, *args, &block) {
        chunk_while(recv, args, block, false)
    }
    def "slice_when" arity 0 (recv, *args, &block) {
        chunk_while(recv, args, block, true)
    }
    def "slice_before"(recv, *args, &block) {
        slice_before_after(recv, args, block, true)
    }
    def "slice_after"(recv, *args, &block) {
        slice_before_after(recv, args, block, false)
    }
    // `minmax_by { |e| ... }` -- `[min_by, max_by]`, computed in ONE pass so
    // the block runs once per element, as CRuby's does. `[nil, nil]` for an
    // empty receiver (not `[]`).
    def "minmax_by" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let key_of = blk.clone();
        type Best = Option<(RubyValue, RubyValue)>;
        // Taken in PAIRS, as `minmax_by_i` does: one comparison orders the
        // two, and each then only has to beat one bound.
        fn absorb(
            (lo, hi): (&mut Best, &mut Best),
            low: (RubyValue, RubyValue),
            high: (RubyValue, RubyValue),
        ) -> Result<(), Signal> {
            let (Some(min), Some(max)) = (&lo, &hi) else {
                (*lo, *hi) = (Some(low), Some(high));
                return Ok(());
            };
            let lowers = crate::value::cmp_or_raise(&low.0, &min.0)? < 0;
            let raises = crate::value::cmp_or_raise(&high.0, &max.0)? > 0;
            if lowers {
                *lo = Some(low);
            }
            if raises {
                *hi = Some(high);
            }
            Ok(())
        }
        let (last, mut lo, mut hi) = fold_each(
            Src::sending(recv),
            (None, None, None),
            move |yielded| Ok((key_of.call_packed(yielded)?, pack(yielded))),
            |(last, lo, hi): &mut (Best, Best, Best), e| {
                let Some(prev) = last.take() else {
                    *last = Some(e);
                    return Ok(());
                };
                match crate::value::cmp_or_raise(&prev.0, &e.0)? {
                    0 => absorb((lo, hi), prev.clone(), prev),
                    c if c < 0 => absorb((lo, hi), prev, e),
                    _ => absorb((lo, hi), e, prev),
                }
            },
        )?;
        blk.settle()?;
        if let Some(e) = last {
            absorb((&mut lo, &mut hi), e.clone(), e)?;
        }
        let pick = |o: Best| o.map_or(RubyValue::Nil, |(_, v)| v);
        blk.finish(|| RubyValue::Array(array_new(vec![pick(lo), pick(hi)])))
    }
    // `each_entry` -- like `each`, but yields the PACKED element where `each`
    // passes the raw values through. That is the entire difference, and it is
    // only observable when the receiver's `each` yields MORE THAN ONE value
    // (oracle-verified against a class whose `each` does `yield 1; yield 2, 3;
    // yield`):
    //
    //   each_entry { |x| }  sees  1, [2, 3], nil
    //   each       { |x| }  sees  1,  2,     nil
    //
    // Answers the receiver.
    def "each_entry"(recv, *args, &block) {
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let each = blk.clone();
        for_each(Src::forwarding(recv, args), move |yielded| each.call_packed(yielded))?;
        blk.finish(|| recv.clone())
    }
    // `chunk { |x| key }` -- groups CONSECUTIVE elements sharing a `==`-equal
    // block key into `[key, [elements...]]` pairs, lazily (see [`chunked`]).
    def "chunk" arity 0 (recv, *args, &block) {
        reject_args(args)?;
        let blk = block_or_enum!(recv, args, block);
        Ok(chunked(recv, blk))
    }
    // `zip(*others)` -- pairs each element of the receiver with the same-index
    // element of every `other` (nil past an `other`'s end), returning the Array
    // of tuples, or yielding each tuple to a block and answering nil.
    def "zip"(recv, *args, &block) {
        let columns = args
            .iter()
            .map(crate::builtins::convert::check_to_ary)
            .collect::<Result<Option<Vec<_>>, _>>()?;
        // One that is not an Array makes ruby read them ALL through external
        // enumerators, one element per row, so an endless one is fine.
        let columns = match columns {
            Some(columns) => columns,
            None => args.iter().map(external_each).collect::<Result<_, _>>()?,
        };
        let blk = UserBlock::given(block);
        let each = blk.clone();
        let at = std::sync::atomic::AtomicUsize::new(0);
        let done: Vec<std::sync::atomic::AtomicBool> =
            columns.iter().map(|_| false.into()).collect();
        let rows = fold_each(
            Src::sending(recv),
            Vec::new(),
            move |yielded| {
                use std::sync::atomic::Ordering::Relaxed;
                let i = at.fetch_add(1, Relaxed);
                let mut row = Vec::with_capacity(1 + columns.len());
                row.push(pack(yielded));
                for (column, done) in columns.iter().zip(&done) {
                    row.push(match column {
                        RubyValue::Array(a) => a.lock().get(i).cloned().unwrap_or(RubyValue::Nil),
                        RubyValue::Enumerator(e) if !done.load(Relaxed) => {
                            match crate::builtins::enumerator::pull_next(e)? {
                                Some(vals) => pack(&vals),
                                None => {
                                    done.store(true, Relaxed);
                                    RubyValue::Nil
                                }
                            }
                        }
                        _ => RubyValue::Nil,
                    });
                }
                let row = RubyValue::Array(array_new(row));
                match &each {
                    Some(b) => b.call(&[row]).map(|_| None),
                    None => Ok(Some(row)),
                }
            },
            |out: &mut Vec<RubyValue>, row| {
                out.extend(row);
                Ok(())
            },
        )?;
        match blk {
            Some(b) => b.finish(|| RubyValue::Nil),
            None => Ok(RubyValue::Array(array_new(rows))),
        }
    }
    // `compact` -- the receiver's elements as an Array with every `nil` dropped.
    def "compact" arity 0 (recv, *args, &_block) {
        reject_args(args)?;
        let RubyValue::Array(all) = collect_to_a(Src::sending(recv))? else {
            unreachable!("to_a always answers an Array")
        };
        let kept: Vec<RubyValue> = all.lock().iter().filter(|e| !e.is_nil()).cloned().collect();
        Ok(RubyValue::Array(array_new(kept)))
    }
    // `cycle([n]) { ... }` -- yields every element `n` times (forever when `n`
    // is omitted); a blockless call answers an Enumerator. An empty receiver
    // (or `n <= 0`) yields nothing and returns nil.
    def "cycle"(recv, *args, &block) {
        check_arity(args.len(), 0, Some(1))?;
        let blk = UserBlock::new(block_or_enum!(recv, args, block));
        let times = match args.first() {
            None | Some(RubyValue::Nil) => None,
            Some(v) => Some(crate::builtins::convert::to_index(v)?),
        };
        if times.is_some_and(|n| n <= 0) {
            return Ok(RubyValue::Nil);
        }
        // The first round yields as it reads, so a receiver whose `each`
        // never ends still yields.
        let each = blk.clone();
        let items = fold_each(
            Src::sending(recv),
            Vec::new(),
            move |yielded| {
                each.call_packed(yielded)?;
                Ok(yielded.to_vec())
            },
            |out: &mut Vec<Vec<RubyValue>>, e| {
                out.push(e);
                Ok(())
            },
        )?;
        blk.settle()?;
        if items.is_empty() {
            return Ok(RubyValue::Nil);
        }
        let mut round = 1i64;
        while times.is_none_or(|n| round < n) {
            for e in &items {
                blk.call_packed(e)
                    .or_else(|sig| blk.settle().and(Err(sig)))?;
            }
            round = round.saturating_add(1);
        }
        Ok(RubyValue::Nil)
    }
    // `chain(*others)` -- an Enumerator over this collection's elements followed
    // by each `other`'s (materialized eagerly; the enumerator drives `each`).
    def "chain"(recv, *args, &_block) {
        let mut sources = Vec::with_capacity(args.len() + 1);
        sources.push(recv.clone());
        sources.extend(args.iter().cloned());
        Ok(crate::builtins::enumerator::chain_of(sources))
    }
    // `to_set` -- a `Set` of the receiver's elements (deduplicated on insert).
    def "to_set" params "*args, &block"(recv, *args, &block) {
        to_set_own(Src::sending(recv), args, block)
    }
    def "lazy" arity 0 (recv, *_args, &_block) {
        Ok(crate::builtins::lazy::make_lazy(recv))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::array_new;

    fn ints(vals: &[i64]) -> RubyValue {
        RubyValue::Array(array_new(vals.iter().map(|v| RubyValue::Int(*v)).collect()))
    }

    /// Drive a lazy Enumerator (e.g. `chunk_while`'s Generator) to its Array and
    /// return that Array's `#inspect`.
    fn drive(e: RubyValue) -> String {
        crate::dispatch::send_value(&e, crate::Symbol::intern("to_a"), &[], None)
            .unwrap()
            .inspect_string()
    }

    /// `min(n)`/`max(n)` answer the n smallest/largest as an Array --
    /// ascending for `min`, DESCENDING for `max` (CRuby's nsmallest/
    /// nlargest). Oracle-verified.
    #[test]
    fn min_with_a_count_answers_the_n_smallest_ascending() {
        let out = enumerable_send(&ints(&[5, 1, 4, 2, 3]), "min", &[RubyValue::Int(3)], None)
            .unwrap()
            .unwrap();
        assert_eq!(out.inspect_string(), "[1, 2, 3]");
    }

    #[test]
    fn max_with_a_count_answers_the_n_largest_descending() {
        let out = enumerable_send(&ints(&[5, 1, 4, 2, 3]), "max", &[RubyValue::Int(3)], None)
            .unwrap()
            .unwrap();
        assert_eq!(out.inspect_string(), "[5, 4, 3]");
    }

    /// A count larger than the collection just yields everything.
    #[test]
    fn min_max_with_a_count_past_the_end_yields_everything() {
        let out = enumerable_send(&ints(&[2, 1]), "min", &[RubyValue::Int(9)], None)
            .unwrap()
            .unwrap();
        assert_eq!(out.inspect_string(), "[1, 2]");
    }

    #[test]
    fn min_with_a_zero_count_is_empty() {
        let out = enumerable_send(&ints(&[3, 1]), "min", &[RubyValue::Int(0)], None)
            .unwrap()
            .unwrap();
        assert_eq!(out.inspect_string(), "[]");
    }

    /// The blockless no-count forms are unaffected.
    #[test]
    fn min_max_without_a_count_still_answer_a_single_element() {
        let min = enumerable_send(&ints(&[5, 1, 4]), "min", &[], None)
            .unwrap()
            .unwrap();
        assert_eq!(min.inspect_string(), "1");
        let max = enumerable_send(&ints(&[5, 1, 4]), "max", &[], None)
            .unwrap()
            .unwrap();
        assert_eq!(max.inspect_string(), "5");
    }

    /// A comparison block drives the ordering for the n-form too.
    #[test]
    fn min_with_a_count_and_a_comparison_block() {
        // Reverse the comparison, so "min" picks the largest.
        let cmp: crate::RProc = crate::RProc::new(|args: &[RubyValue]| {
            let (RubyValue::Int(a), RubyValue::Int(b)) = (&args[0], &args[1]) else {
                panic!("ints only")
            };
            Ok(RubyValue::Int((b - a).signum()))
        });
        let out = enumerable_send(
            &ints(&[5, 1, 4]),
            "min",
            &[RubyValue::Int(2)],
            Some(RubyValue::Proc(cmp)),
        )
        .unwrap()
        .unwrap();
        assert_eq!(out.inspect_string(), "[5, 4]");
    }

    /// A negative count is CRuby's ArgumentError (registry-less: a panic).
    #[test]
    fn min_with_a_negative_count_is_an_argument_error() {
        let r = std::panic::catch_unwind(|| {
            enumerable_send(&ints(&[1]), "min", &[RubyValue::Int(-1)], None)
        });
        assert!(r.is_err());
    }

    /// `to_h`'s block maps each element to its pair; the block sees the RAW
    /// yielded values (an Array yields one value per element).
    #[test]
    fn to_h_maps_elements_through_a_block() {
        let blk: crate::RProc = crate::RProc::new(|args: &[RubyValue]| {
            let RubyValue::Int(i) = &args[0] else {
                panic!("ints only")
            };
            Ok(RubyValue::Array(array_new(vec![
                RubyValue::Int(*i),
                RubyValue::Int(i * i),
            ])))
        });
        let out = enumerable_send(&ints(&[1, 2, 3]), "to_h", &[], Some(RubyValue::Proc(blk)))
            .unwrap()
            .unwrap();
        assert_eq!(out.inspect_string(), "{1 => 1, 2 => 4, 3 => 9}");
    }

    /// A block answering a non-pair is a TypeError/ArgumentError citing the
    /// element's INDEX, matching enum.c.
    #[test]
    fn to_h_rejects_a_non_pair_block_result() {
        let blk: crate::RProc = crate::RProc::new(|_| Ok(RubyValue::Int(1)));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            enumerable_send(&ints(&[1]), "to_h", &[], Some(RubyValue::Proc(blk)))
        }));
        assert!(r.is_err());
    }

    /// `chunk_while` and `slice_when` are exact negations -- the same cut
    /// points, chosen on opposite truth values. Both return a lazy Enumerator
    /// (driven here with `to_a`). Oracle-verified:
    ///   [1,2,4,9,10,11,12,15].slice_when  { |i,j| i+1 != j }.to_a
    ///   [1,2,4,9,10,11,12,15].chunk_while { |i,j| i+1 == j }.to_a
    /// both => [[1,2],[4],[9,10,11,12],[15]]
    #[test]
    fn chunk_while_and_slice_when_are_negations_of_each_other() {
        let a = ints(&[1, 2, 4, 9, 10, 11, 12, 15]);
        let adjacent = RProc::new(|args: &[RubyValue]| {
            let (RubyValue::Int(i), RubyValue::Int(j)) = (&args[0], &args[1]) else {
                unreachable!("the driver walks an Integer array")
            };
            Ok(RubyValue::Bool(i + 1 == *j))
        });
        let gap = RProc::new(|args: &[RubyValue]| {
            let (RubyValue::Int(i), RubyValue::Int(j)) = (&args[0], &args[1]) else {
                unreachable!("the driver walks an Integer array")
            };
            Ok(RubyValue::Bool(i + 1 != *j))
        });
        let want = "[[1, 2], [4], [9, 10, 11, 12], [15]]";
        let c = enumerable_send(&a, "chunk_while", &[], Some(RubyValue::Proc(adjacent)))
            .unwrap()
            .unwrap();
        assert_eq!(drive(c), want);
        let s = enumerable_send(&a, "slice_when", &[], Some(RubyValue::Proc(gap)))
            .unwrap()
            .unwrap();
        assert_eq!(drive(s), want);
    }

    /// Neither an empty nor a one-element receiver ever runs the block
    /// (there is no adjacent pair to test); the resulting Enumerator drives to
    /// `[]` and `[[7]]`.
    #[test]
    fn chunk_while_on_short_receivers_never_calls_the_block() {
        let never = || RProc::new(|_: &[RubyValue]| unreachable!("no adjacent pair exists"));
        let e = enumerable_send(
            &ints(&[]),
            "chunk_while",
            &[],
            Some(RubyValue::Proc(never())),
        )
        .unwrap()
        .unwrap();
        assert_eq!(drive(e), "[]");
        let one = enumerable_send(
            &ints(&[7]),
            "chunk_while",
            &[],
            Some(RubyValue::Proc(never())),
        )
        .unwrap()
        .unwrap();
        assert_eq!(drive(one), "[[7]]");
    }

    /// A `slice_before` match at the very START opens the first slice
    /// rather than closing an empty one -- `[[1,2,3]]`, not `[[], [1,2,3]]`.
    #[test]
    fn slice_before_does_not_emit_a_leading_empty_slice() {
        let is_one = RProc::new(|args: &[RubyValue]| {
            Ok(RubyValue::Bool(matches!(args[0], RubyValue::Int(1))))
        });
        let out = enumerable_send(
            &ints(&[1, 2, 3]),
            "slice_before",
            &[],
            Some(RubyValue::Proc(is_one)),
        )
        .unwrap()
        .unwrap();
        let out = enumerable_send(&out, "to_a", &[], None).unwrap().unwrap();
        assert_eq!(out.inspect_string(), "[[1, 2, 3]]");
    }

    /// `minmax_by` answers `[nil, nil]` for an empty receiver -- not `[]`.
    #[test]
    fn minmax_by_on_an_empty_receiver_is_a_nil_pair() {
        let id = RProc::new(|args: &[RubyValue]| Ok(args[0].clone()));
        let out = enumerable_send(&ints(&[]), "minmax_by", &[], Some(RubyValue::Proc(id)))
            .unwrap()
            .unwrap();
        assert_eq!(out.inspect_string(), "[nil, nil]");
    }

    /// `grep` selects by `===`, so a Range argument covers.
    #[test]
    fn grep_selects_by_case_equality() {
        let out = enumerable_send(
            &ints(&[1, 2, 3, 4, 5]),
            "grep",
            &[crate::builtins::range::range_value(
                Some(RubyValue::Int(2)),
                Some(RubyValue::Int(4)),
                false,
            )],
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(out.inspect_string(), "[2, 3, 4]");
    }
}

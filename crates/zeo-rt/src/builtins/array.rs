//! `Array` (CRuby array.c) -- the instance surface. An argument of the
//! wrong type is CRuby's real TypeError, never a silent fall-through.

use crate::RubyValue;
use crate::builtins::enumerable::{self, own_row};
use crate::builtins::{
    arg_error, arg_int, block_or_enum, convert, index_error, inherited_row, type_error,
};
use zeo_macros::ruby_class;

/// `arr[1..3]` -- the ordinary Range slice: an out-of-range begin answers
/// nil, and an end past the last element clamps rather than raising.
fn range_slice(
    rary: &crate::RArray,
    start: Option<&RubyValue>,
    end: Option<&RubyValue>,
    exclusive: bool,
) -> Result<RubyValue, crate::Signal> {
    // CRuby's `rb_range_beg_len` converts BOTH endpoints with `NUM2LONG`
    // before it asks anything about the array, so an endpoint that is not an
    // index is an ERROR rather than a miss: a bignum raises RangeError, a
    // String raises TypeError, and a Float truncates. `nil` answers the
    // array's own edge -- a beginless or endless range, not a conversion.
    let bound = |v: Option<&RubyValue>| match v {
        None | Some(RubyValue::Nil) => Ok(None),
        Some(v) => convert::to_index(v).map(Some),
    };
    let s = bound(start)?;
    let e = bound(end)?;
    let guard = rary.lock();
    let n = guard.len() as i64;
    let s = match s {
        Some(v) if v < 0 => v + n,
        Some(v) => v,
        None => 0,
    };
    let e = match e {
        Some(v) => {
            let v = if v < 0 { v + n } else { v };
            if exclusive { v - 1 } else { v }
        }
        None => n - 1,
    };
    if s < 0 || s > n {
        return Ok(RubyValue::Nil);
    }
    let e = e.min(n - 1);
    Ok(RubyValue::Array(crate::array_new(if e < s {
        Vec::new()
    } else {
        guard[s as usize..=e as usize].to_vec()
    })))
}

/// An arithmetic sequence's endpoint or step, as an array index. CRuby's
/// `NUM2LONG` truncates toward zero, which is why `(1.5..5.5).step(2)`
/// slices from 1 through 5.
fn seq_index(v: &RubyValue) -> i64 {
    match v {
        RubyValue::Int(n) => *n,
        // `as i64` saturates, and any index that far out is out of range
        // either way.
        other => crate::builtins::numeric::num_to_f64_unchecked(other) as i64,
    }
}

/// `arr[(1..10).step(2)]` -- CRuby's `rb_arithmetic_sequence_beg_len_step`
/// reduced to the span `(begin, len)` plus a stride.
///
/// A sequence is stricter than the equivalent Range: where `arr[20..30]`
/// answers nil, `arr[(20..30).step(2)]` raises. The exception is a step of
/// exactly 1, which CRuby routes through the ordinary Range slice instead --
/// so `arr[(20..30).step(1)]` IS nil.
fn arith_seq_slice(rary: &crate::RArray, seq: &RubyValue) -> Result<RubyValue, crate::Signal> {
    let (begin, end, step, exclude_end) = crate::builtins::enumerator::arith_seq_parts(seq)
        .expect("the caller checked this is an arithmetic sequence");
    let stride = seq_index(step);
    if stride == 0 {
        return Err(arg_error!("slice step cannot be zero"));
    }
    // A beginless sequence starts at the array's own beginning.
    let begin = match begin {
        RubyValue::Nil => None,
        v => Some(v),
    };
    if stride == 1 {
        return range_slice(rary, begin, end, exclude_end);
    }
    // A descending sequence walks the SAME span from its far end, so the
    // endpoints swap -- and an exclusive end, now the span's low side,
    // excludes the first index rather than the last.
    let (low, high, mut excl) = if stride < 0 {
        (end, begin, false)
    } else {
        (begin, end, exclude_end)
    };
    let bump = (stride < 0 && exclude_end && low.is_some()) as i64;
    let n = rary.lock().len() as i64;
    let mut b = low.map_or(0, seq_index) + bump;
    let mut e = match high {
        Some(v) => seq_index(v),
        None => {
            excl = false;
            -1
        }
    };
    let out_of_range = || crate::builtins::range_error!("{} out of range", seq.inspect_string());
    if b < 0 {
        b += n;
        if b < 0 {
            return Err(out_of_range());
        }
    }
    if e < 0 {
        e += n;
    }
    if !excl {
        e += 1;
    }
    let len = (e - b).max(0);
    if b > n || len > n {
        return Err(out_of_range());
    }
    let guard = rary.lock();
    let mut out = Vec::new();
    if stride > 0 {
        let mut i = b;
        while i < (b + len).min(n) {
            out.push(guard[i as usize].clone());
            i += stride;
        }
    } else if len > 0 {
        let mut i = (b + len - 1).min(n - 1);
        while i >= b {
            out.push(guard[i as usize].clone());
            i += stride;
        }
    }
    Ok(RubyValue::Array(crate::array_new(out)))
}

ruby_class! {
    Array = zeo_abi::ARRAY_CLASS < zeo_abi::OBJECT_CLASS;
    receiver rary = crate::RubyValue::Array;
    include zeo_abi::ENUMERABLE_CLASS;

    // `Array[1, 2, 3]` -- the literal-like constructor, which takes its
    // arguments as the elements rather than as a size and a fill.
    def self."[]" allocs (_recv, *items, &_block) {
        Ok(RubyValue::Array(crate::array_new(items.to_vec())))
    }

    // `Array.new(size = 0, default = nil)` / `Array.new(size) { |i| ... }`.
    // Reached through `class_method_table` on a `RubyValue::Class` receiver
    // -- `Array` has no generated struct, so there is no constructor for
    // `Class#new`'s ordinary allocator path to find.
    //
    // The default-value form SHARES one object across every slot (real
    // Ruby: `a = Array.new(2, "x"); a[0] << "!"` changes `a[1]` too), which
    // is exactly why the block form exists; a `RubyValue` clone is a handle
    // clone, so that sharing is inherited rather than needing to be built.
    // `Array.try_convert(obj)`: `obj` if it's already an Array, its `to_ary`
    // if it defines one (which must yield an Array or nil), else nil. Unlike
    // `Array(obj)` it never wraps or raises for a non-convertible value.
    // Answers the object it was handed, so a `class L < Array` stays an `L`.
    def self."try_convert" (_recv, arg) {
        Ok(convert::try_convert_value(arg, "Array", "to_ary")?.unwrap_or(RubyValue::Nil))
    }
    def self."new" allocs (_recv, size?, fill?, &block) {
        let out = crate::array_new(Vec::new());
        initialize_into(&out, size, fill, block.as_ref())?;
        Ok(RubyValue::Array(out))
    }

    def "[]" | "slice" cfunc (recv, index, len?) {
        // NO up-front whole-Vec snapshot: a plain `arr[i]` in a loop must be
        // O(1), not O(n) (bm_huffman spent 250s cloning arrays here). The
        // two slice shapes copy only the requested span, under the lock; any
        // dispatch-capable conversion (`to_int` ducks) runs BEFORE locking,
        // so user code can never re-enter this array while it is held.
        // `arr[start, len]`.
        if let Some(len) = len {
            let (start, len) = (arg_int!(index), arg_int!(len));
            let guard = rary.lock();
            let n = guard.len() as i64;
            let start = if start < 0 { start + n } else { start };
            if start < 0 || start > n || len < 0 {
                return Ok(RubyValue::Nil);
            }
            // Saturating: `len` comes straight from user code, and release
            // builds have overflow-checks off, so a plain `start + len` with
            // `len` near `i64::MAX` wraps NEGATIVE -- the `.min(n)` clamp then
            // reads false and the slice index panics. ruby clamps to the end.
            let end = start.saturating_add(len).min(n);
            return Ok(RubyValue::Array(crate::array_new(
                guard[start as usize..end as usize].to_vec(),
            )));
        }
        match index {
            // The plain-Int index FIRST: it is the hot shape, and putting it
            // ahead of the arith-seq guard keeps that probe (a class walk)
            // off every `arr[i]`.
            RubyValue::Int(i) => Ok(crate::array_get(rary, *i)),
            // `arr[1..3]` -- Range slicing.
            RubyValue::Range(__rg) => {
                let (start, end, exclusive) = __rg.parts();
                range_slice(rary, start, end, exclusive)
            }
            // `arr[(1..10).step(2)]` -- an arithmetic sequence slices with a
            // STRIDE (CRuby's `rb_arithmetic_sequence_beg_len_step`).
            other if crate::builtins::enumerator::arith_seq_parts(other).is_some() => {
                arith_seq_slice(rary, other)
            }
            other if let Some(RubyValue::Range(r)) = range_payload(other) => {
                let (start, end, exclusive) = r.parts();
                range_slice(rary, start, end, exclusive)
            }
            other => {
                let i = convert::to_index(other)?;
                Ok(crate::array_get(rary, i))
            }
        }
    }
    def "[]=" cfunc (recv, index, second, third?) {
        // The frozen check comes FIRST -- before length/index validation --
        // matching CRuby's `rb_ary_modify_check` at the top of the mutator
        // (oracle-verified ordering: FrozenError wins over a negative
        // length, a too-small index, and an out-of-range range alike).
        check_frozen(rary, recv)?;
        // `arr[start, len] = val` / `arr[range] = val` -- CRuby's splice
        // (rb_ary_splice): the removed span is replaced by the VALUE's
        // `to_ary` coercion's elements (a plain Array as-is; an object
        // without `to_ary` inserts as one element). The expression value is
        // the object as written, never the coercion.
        if let Some(value) = third {
            let (start, len) = (arg_int!(index), arg_int!(second));
            array_splice(rary, start, len, value)?;
            return Ok(value.clone());
        }
        if !matches!(index, RubyValue::Int(_))
            && let Some(range) = range_payload(index)
        {
            // A range whose begin lands before the front is a RangeError
            // (`rb_range_beg_len`'s err path), NOT the scalar forms'
            // IndexError.
            let (start, len) = range_span(&range, crate::array_len(rary), SpanEnd::Open)?
                .ok_or_else(|| range_out_of(index))?;
            array_splice(rary, start, len, second)?;
            return Ok(second.clone());
        }
        let i = arg_int!(index);
        if crate::array_set(rary, i, second.clone()) {
            Ok(second.clone())
        } else {
            // `minimum:` is the NUMBER `-len`, so an empty array reads
            // `minimum: 0` -- not a literal minus in front of the length,
            // which spelled it `-0` (CRuby's `rb_ary_store`).
            Err(index_error!(
                "index {i} too small for array; minimum: {}",
                -(crate::array_len(rary) as i64)
            ))
        }
    }
    def "<<" arity 1 | "push" | "append"(recv, *args, &_block) {
        // `push` is variadic (0+ args) in real Ruby; `<<` is arity 1, but
        // the parser only ever emits it with one argument, so one row
        // serves both.
        let arr = rary;
        check_frozen(arr, recv)?;
        // ONE lock for the whole argument list, and no boxed per-element
        // return: `array_push` re-locked and built a throwaway
        // `RubyValue::Array` per element. Clones under the lock are Arc
        // bumps only -- no user code can run.
        let mut g = arr.lock();
        for a in args {
            g.push(a.clone());
        }
        drop(g);
        Ok(recv.clone())
    }
    def "length" | "size" (recv) {
        Ok(RubyValue::Int(crate::array_len(rary)))
    }
    // `member?` is deliberately NOT an alias here: ruby owns `include?` on
    // Array and `member?` only on Enumerable, so declaring both would put
    // `member?` in `Array.instance_methods(false)` and report its `.owner` as
    // Array. It reaches Enumerable's generic row through the ancestry instead.
    def "include?" (recv, arg) {
        Ok(RubyValue::Bool(crate::array_include(rary, arg)?))
    }
    def "empty?" (recv) {
        Ok(RubyValue::Bool(crate::array_len(rary) == 0))
    }
    // The count is bound by the DSL, so an extra argument is CRuby's own
    // ArgumentError rather than a silently dropped one.
    def "first" params "n = nil"(recv, n?) {
        // `first(n)` is Enumerable's n-form (next ancestor in the chain
        // implements it) -- only the 0-arg head accessor lives here. A negative
        // count is caught here so it carries Array's own message ("negative
        // array size"), distinct from Enumerable's generic one.
        if let Some(arg) = n {
            let n = convert::to_index(arg)?;
            if n < 0 {
                return Err(arg_error!("negative array size"));
            }
            return crate::builtins::enumerable::enumerable_send(
                recv, "first", &[RubyValue::Int(n)], None,
            )
            .expect("Enumerable implements first(n)");
        }
        Ok(crate::array_get(rary, 0))
    }
    // `last`/`last(n)` mirror `pop`'s dual return: bare answers ONE element
    // (nil when empty), `last(n)` an ARRAY of up to the last n, in original
    // order (`n` past the length takes what's there; `n == 0` is `[]`).
    def "last" params "n = nil"(recv, n?) {
        let items = rary.lock();
        let Some(n) = count_arg(n)? else {
            return Ok(items.last().cloned().unwrap_or(RubyValue::Nil));
        };
        let at = items.len().saturating_sub(n);
        Ok(RubyValue::Array(crate::array_new(items[at..].to_vec())))
    }
    def "to_a" (recv) {
        Ok(recv.clone())
    }
    def "+" (recv, other) {
        let other = &convert::to_rary(other)?;
        let mut out = rary.lock().to_vec();
        out.extend(other.lock().iter().cloned());
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "-" (recv, other) {
        let theirs = crate::collections::array_snapshot(&convert::to_rary(other)?);
        let kept = without(crate::collections::array_snapshot(rary), &[theirs])?;
        Ok(RubyValue::Array(crate::array_new(kept)))
    }
    // `arr * n` repeats; `arr * "sep"` joins (real Ruby's dual form --
    // CRuby probes `to_str` first, then falls through to the count).
    def "*" (recv, other) {
        if let Some(sep) = convert::check_to_str(other)? {
            return join(recv, &[sep], None);
        }
        let n = convert::to_index(other)?;
        if n < 0 {
            return Err(arg_error!("negative argument"));
        }
        let base = rary.lock().clone();
        let total = (base.len() as i64)
            .checked_mul(n)
            .filter(|t| *t <= ARY_MAX_SIZE)
            .ok_or_else(|| arg_error!("argument too big"))?;
        let mut out = reserved(total as usize)?;
        if total > 0 {
            for _ in 0..n {
                out.extend(base.iter().cloned());
            }
        }
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "&" (recv, other) {
        let theirs = crate::collections::array_snapshot(&convert::to_rary(other)?);
        Ok(RubyValue::Array(crate::array_new(common(&crate::collections::array_snapshot(rary), &theirs)?)))
    }
    // Variadic siblings of `&`/`-`: `intersection` keeps self's elements
    // present in EVERY argument (uniq'd); `difference` keeps self's elements
    // absent from ALL arguments (duplicates preserved, like `-`).
    def "intersection"(recv, *args, &_block) {
        let mut kept = crate::collections::array_snapshot(rary);
        for other in args {
            kept = common(&kept, &crate::collections::array_snapshot(&convert::to_rary(other)?))?;
        }
        Ok(RubyValue::Array(crate::array_new(kept)))
    }
    def "difference"(recv, *args, &_block) {
        let kept = without(crate::collections::array_snapshot(rary), &set_op_args(args)?)?;
        Ok(RubyValue::Array(crate::array_new(kept)))
    }
    // `|` is the BINARY operator (`a | b`); `union` is its variadic sibling
    // (`a.union(b, c, ...)`, zero args = a uniq'd copy of self). Both drop
    // later duplicates, keeping first-occurrence order.
    def "|" (recv, other) {
        let others = set_op_args(std::slice::from_ref(other))?;
        Ok(RubyValue::Array(crate::array_new(union_of(rary, &others)?)))
    }
    def "union"(recv, *args, &_block) {
        let others = set_op_args(args)?;
        Ok(RubyValue::Array(crate::array_new(union_of(rary, &others)?)))
    }
    def "<=>" (recv, other) {
        let Some(RubyValue::Array(other)) = &convert::check_to_ary(other)? else {
            return Ok(RubyValue::Nil);
        };
        let me = rary;
        // Comparing an array to itself (including a self-referential one) is 0
        // -- and short-circuiting avoids both a self-deadlock on the shared
        // mutex and unbounded recursion into a cyclic element.
        if std::sync::Arc::ptr_eq(me, other) {
            return Ok(RubyValue::Int(0));
        }
        // Snapshot each side in its own statement so the first lock is released
        // before the second is taken (the two could still alias deeper).
        let a = me.lock().clone();
        let b = other.lock().clone();
        for (x, y) in a.iter().zip(b.iter()) {
            // The first answer that is not `0` IS the answer, whatever it is.
            if matches!(x, RubyValue::Object(_)) || matches!(y, RubyValue::Object(_)) {
                let cmp = crate::symbol::wk::cmp();
                match crate::dispatch::send_value(x, cmp, std::slice::from_ref(y), None)? {
                    RubyValue::Int(0) => continue,
                    v => return Ok(v),
                }
            }
            match x.rb_cmp(y) {
                Some(0) => continue,
                Some(c) => return Ok(RubyValue::Int(c)),
                None => return Ok(RubyValue::Nil),
            }
        }
        Ok(RubyValue::Int((a.len() as i64 - b.len() as i64).signum()))
    }
    def "==" (recv, other) {
        // An object that converts to an Array answers for itself (`other ==
        // self`), CRuby's `rb_ary_equal`; one that does not is never equal.
        if let RubyValue::Object(o) = other
            && o.builtin_payload().is_none()
        {
            let to_ary = crate::symbol::wk::to_ary();
            return Ok(RubyValue::Bool(
                convert::respond_to(other, to_ary)?
                    && crate::builtins::basic_object::rb_equal(other, recv)?,
            ));
        }
        Ok(RubyValue::Bool(recv.rb_eq(other)))
    }
    // `Array#eql?` -- like `==` but per element with `eql?` (class-strict:
    // `1.eql?(1.0)` is false, unlike `==`).
    def "eql?" (recv, arg) {
        let other = match arg {
            RubyValue::Object(o) => o.builtin_payload(),
            other => Some(other.clone()),
        };
        Ok(RubyValue::Bool(match other {
            Some(other @ RubyValue::Array(_)) => deep_eql(recv, &other)?,
            _ => false,
        }))
    }
    // `pop`/`shift` answer ONE element (nil when empty); `pop(n)`/`shift(n)`
    // answer an ARRAY of up to n -- a different return type, not just a
    // different count, which is why the no-arg case can't just be `pop(1)`.
    // `n` past the length takes what's there; `n == 0` is `[]`.
    def "pop"(recv, n?) {
        let handle = rary;
        check_frozen(handle, recv)?;
        let mut guard = handle.lock();
        let Some(n) = count_arg(n)? else {
            return Ok(guard.pop().unwrap_or(RubyValue::Nil));
        };
        let at = guard.len().saturating_sub(n);
        let taken: Vec<RubyValue> = guard.split_off(at);
        Ok(RubyValue::Array(crate::array_new(taken)))
    }
    def "shift"(recv, n?) {
        let handle = rary;
        check_frozen(handle, recv)?;
        let mut guard = handle.lock();
        let Some(n) = count_arg(n)? else {
            return Ok(guard.shift().unwrap_or(RubyValue::Nil));
        };
        let n = n.min(guard.len());
        let rest = guard.split_off(n);
        let taken = std::mem::replace(&mut *guard, rest.into());
        Ok(RubyValue::Array(crate::array_new(taken.into_vec())))
    }
    def "unshift" | "prepend"(recv, *args, &_block) {
        let handle = rary;
        check_frozen(handle, recv)?;
        let mut guard = handle.lock();
        for (i, a) in args.iter().enumerate() {
            guard.insert(i, a.clone());
        }
        drop(guard);
        Ok(recv.clone())
    }
    def "concat"(recv, *args, &_block) {
        check_frozen(rary, recv)?;
        // Snapshot every source BEFORE appending: an argument may alias the
        // receiver (`a.concat(a, a)`), and CRuby copies all sources up front,
        // so the growing receiver never feeds itself (which would grow forever
        // -- `[1,2].concat(a,a)` is 6 elements, not 8).
        let mut extension = Vec::new();
        for a in args {
            let other = &convert::to_rary(a)?;
            extension.extend(other.lock().clone());
        }
        rary.lock().extend(extension);
        Ok(recv.clone())
    }
    // `flatten` / `flatten(depth)`.
    def "flatten"(recv, depth?) {
        let depth = match depth {
            None | Some(RubyValue::Nil) => -1,
            Some(v) => arg_int!(v),
        };
        let items = rary.lock().clone();
        Ok(RubyValue::Array(crate::array_new(flatten_to_depth(
            &items, depth,
        )?)))
    }
    def "compact" (recv) {
        let out = rary
            .lock()
            .iter()
            .filter(|e| !e.is_nil())
            .cloned()
            .collect();
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "uniq" (recv, &block) {
        Ok(RubyValue::Array(crate::array_new(uniq_dedup(rary, block.as_ref())?)))
    }
    def "uniq!" (recv, &block) {
        let h = rary;
        check_frozen(h, recv)?;
        let out = uniq_dedup(h, block.as_ref())?;
        if out.len() == h.lock().len() {
            return Ok(RubyValue::Nil); // no change -- CRuby's nil answer
        }
        check_frozen(h, recv)?;
        *h.lock() = out.into();
        Ok(recv.clone())
    }
    def "assoc" (recv, arg) {
        // Snapshot before locking any element: an element can BE the receiver
        // (`a = [1]; a << a`), and taking `inner`'s guard while the receiver's
        // is still held deadlocks a non-reentrant Mutex. `product` below has
        // taken this shape all along.
        assoc_by(rary, 0, arg)
    }
    def "rassoc" (recv, arg) {
        assoc_by(rary, 1, arg)
    }
    def "product"(recv, *args, &block) {
        // Cartesian product of self with every argument array, CRuby's
        // element order (leftmost varies slowest).
        let mut lists: Vec<Vec<RubyValue>> = vec![rary.lock().to_vec()];
        for a in args {
            let other = &convert::to_rary(a)?;
            lists.push(other.lock().to_vec());
        }
        // The block form STREAMS: it answers self, and may stop long before a
        // product too large to hold.
        if let Some(RubyValue::Proc(p)) = &block {
            each_product(&lists, |t| {
                p.call(&[RubyValue::Array(crate::array_new(t))]).map(|_| ())
            })?;
            return Ok(recv.clone());
        }
        let total = lists
            .iter()
            .try_fold(1i64, |n, l| n.checked_mul(l.len() as i64))
            .ok_or_else(|| crate::builtins::range_error!("too big to product"))?;
        let mut out = reserved(total as usize)?;
        each_product(&lists, |t| {
            out.push(RubyValue::Array(crate::array_new(t)));
            Ok(())
        })?;
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "transpose" (recv) {
        let rows = rary.lock().clone();
        if rows.is_empty() {
            return Ok(RubyValue::Array(crate::array_new(Vec::new())));
        }
        let mut cols: Vec<Vec<RubyValue>> = Vec::new();
        for (ri, row) in rows.iter().enumerate() {
            let r = &convert::to_rary(row)?;
            let r = r.lock().clone();
            if ri == 0 {
                cols = vec![Vec::with_capacity(rows.len()); r.len()];
            } else if r.len() != cols.len() {
                return Err(index_error!("element size differs ({} should be {})", r.len(), cols.len()));
            }
            for (ci, v) in r.into_iter().enumerate() {
                cols[ci].push(v);
            }
        }
        Ok(RubyValue::Array(crate::array_new(
            cols.into_iter().map(|c| RubyValue::Array(crate::array_new(c))).collect(),
        )))
    }
    def "slice!" cfunc (recv, _start, _length?, &_block) {
        let args = __args;
        // `slice!(i)` / `slice!(i, len)` / `slice!(start..end)` -- remove and
        // return the removed span.
        let h = rary;
        check_frozen(h, recv)?;
        let len = h.lock().len() as i64;
        // Range form: remove and return the sub-array (nil if the start is
        // past the end).
        if args.len() == 1
            && let Some(range) = range_payload(&args[0])
        {
            let Some((start, count)) = range_span(&range, len, SpanEnd::Clipped)? else {
                return Ok(RubyValue::Nil);
            };
            let (start, end) = (start as usize, (start + count) as usize);
            let removed: Vec<RubyValue> = h.lock().drain(start..end).collect();
            return Ok(RubyValue::Array(crate::array_new(removed)));
        }
        let i = arg_int!(args, 0);
        let idx = if i < 0 { i + len } else { i };
        if idx < 0 || idx > len {
            return Ok(RubyValue::Nil);
        }
        match args.len() {
            1 => {
                if idx == len {
                    return Ok(RubyValue::Nil);
                }
                Ok(h.lock().remove(idx as usize))
            }
            2 => {
                // A NEGATIVE length is nil, not an empty slice: `rb_ary_splice`
                // rejects it before removing anything, so `a.slice!(1, -1)`
                // answers nil and leaves the array alone.
                let n = arg_int!(args, 1);
                if n < 0 {
                    return Ok(RubyValue::Nil);
                }
                let end = idx.saturating_add(n).min(len) as usize;
                let removed: Vec<RubyValue> = h.lock().drain(idx as usize..end).collect();
                Ok(RubyValue::Array(crate::array_new(removed)))
            }
            n => unreachable!("the header admits 1..2 arguments, not {n}"),
        }
    }
    def "reverse" (recv) {
        let mut out = rary.lock().to_vec();
        out.reverse();
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "reverse!" (recv) {
        check_frozen(rary, recv)?;
        rary.lock().reverse();
        Ok(recv.clone())
    }
    def "join" as join (recv, arg?) {
        // BYTE concatenation under the encoding-compatibility rule, the same
        // way `String#+` does it -- never through the lossy display text,
        // which replaced every non-UTF-8 byte with U+FFFD and so could not
        // rejoin the pieces of a compressed stream (or anything else binary).
        // An absent separator falls back to `$,`, the output field
        // separator -- ruby reads it at the CALL, so a program that sets it
        // around one `join` gets it for that call only.
        let sep = match arg {
            None | Some(RubyValue::Nil) => crate::builtins::kernel::output_separator("$,"),
            Some(other) => Some(convert::to_rstr(other)?.lock().clone()),
        };
        let elems = rary.lock().clone();
        let mut out = crate::string_new(String::new()).lock().clone();
        // The receiver joins the traversal stack before its elements are
        // walked, so an element that IS the receiver reads as its own
        // ancestor rather than being descended into.
        let mut seen = crate::value::recursion::Visited::default();
        seen.with(recv, |seen| join_into(&mut out, &elems, sep.as_ref(), seen))
            .unwrap_or_else(|| Err(recursive_join_error()))?;
        Ok(RubyValue::Str(crate::collections::string_wrap(out)))
    }
    def "index" | "find_index" cfunc (recv, arg?, &block) {
        let Some(test) = search_test(arg, block.as_ref()) else {
            return Ok(crate::builtins::enumerator::enumerator_for(recv, __RUBY_METHOD, &[]));
        };
        // Live per-element probes: neither the block nor `rb_eq` (a user
        // `==`) ever runs under the receiver's lock.
        let mut i = 0usize;
        loop {
            let Some(e) = rary.lock().get(i).cloned() else {
                return Ok(RubyValue::Nil);
            };
            if test(&e)? {
                return Ok(RubyValue::Int(i as i64));
            }
            i += 1;
        }
    }
    // `rindex(obj)` matches by `==` from the right; `rindex { |e| }` finds
    // the last element the block answers truthy for.
    def "rindex" cfunc (recv, arg?, &block) {
        let Some(test) = search_test(arg, block.as_ref()) else {
            return Ok(crate::builtins::enumerator::enumerator_for(recv, "rindex", &[]));
        };
        Ok(match scan_from_the_right(rary, test)? {
            Some((i, _)) => RubyValue::Int(i as i64),
            None => RubyValue::Nil,
        })
    }
    // `rfind` is `find` scanning from the right -- the last element the block
    // accepts, else what `ifnone` answers, else nil.
    def "rfind" cfunc (recv, ifnone?, &block) {
        let p = block_or_enum!(recv, __args, block);
        let found = scan_from_the_right(rary, |e| Ok(p.call(std::slice::from_ref(e))?.truthy()))?;
        match found {
            Some((_, e)) => Ok(e),
            None => enumerable::call_ifnone(ifnone),
        }
    }
    def "dig" cfunc (recv, key, *rest, &_block) {
        let cur = index_only(recv, key)?;
        if rest.is_empty() {
            return Ok(cur);
        }
        // After our own first index, remaining keys recurse through the
        // intermediate's OWN `dig` (real Ruby's rule) -- a non-diggable there
        // raises TypeError rather than being indexed via some unrelated `[]`.
        crate::dispatch::obj_dig(cur, rest)
    }
    def "fetch" cfunc (recv, arg1, arg2?, &block) {
        if block.is_some() && arg2.is_some() {
            crate::builtins::warning::rb_warn("block supersedes default value argument");
        }
        let i = arg_int!(arg1);
        let items = rary.lock().clone();
        let n = items.len() as i64;
        let idx = if i < 0 { i + n } else { i };
        if (0..n).contains(&idx) {
            return Ok(items[idx as usize].clone());
        }
        // The BLOCK outranks a positional default -- which is what the warning
        // above says. It is yielded the ORIGINAL index, not the wrapped one.
        if let Some(RubyValue::Proc(p)) = &block {
            return p.call(std::slice::from_ref(arg1));
        }
        if let Some(default) = arg2 {
            return Ok(default.clone());
        }
        if let Some(RubyValue::Proc(p)) = &block {
            return p.call(&[RubyValue::Int(i)]);
        }
        Err(index_error!("index {i} outside of array bounds: {}...{n}", -n))
    }
    // `fetch_values(*indices)` -- each index fetched strictly (an out-of-range
    // index raises IndexError, or is passed to the block if one is given).
    def "fetch_values" params "*indexes, &block"(recv, *args, &block) {
        let items = rary.lock().clone();
        let n = items.len() as i64;
        let mut out = Vec::with_capacity(args.len());
        for arg in args {
            let i = convert::to_index(arg)?;
            let idx = if i < 0 { i + n } else { i };
            if (0..n).contains(&idx) {
                out.push(items[idx as usize].clone());
            } else if let Some(RubyValue::Proc(p)) = &block {
                out.push(p.call(&[RubyValue::Int(i)])?);
            } else {
                return Err(index_error!("index {i} outside of array bounds: {}...{n}", -n));
            }
        }
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "delete" (recv, arg, &block) {
        let handle = rary;
        // Two phases so a user `==` never runs under the lock: probe per
        // element, then retain by identity of the matched slots. The LAST
        // matched element is kept, because that -- not the argument -- is what
        // ruby answers: `[Always.new].delete(1)` gives back the `Always`.
        let mut matched = Vec::new();
        let mut last_match: Option<RubyValue> = None;
        let mut i = 0usize;
        loop {
            let e = {
                let guard = handle.lock();
                match guard.get(i) {
                    Some(e) => e.clone(),
                    None => break,
                }
            };
            if crate::builtins::basic_object::rb_equal(&e, arg)? {
                matched.push(i);
                last_match = Some(e);
            }
            i += 1;
        }
        if !matched.is_empty() {
            // Only a delete that has something to delete is a modification.
            check_frozen(handle, recv)?;
            let mut guard = handle.lock();
            let mut idx = 0usize;
            guard.retain(|_| {
                let hit = matched.binary_search(&idx).is_ok();
                idx += 1;
                !hit
            });
            return Ok(last_match.unwrap_or_else(|| (*arg).clone()));
        }
        // Not found: a block supplies the answer (yielded the searched value),
        // else nil.
        match &block {
            Some(RubyValue::Proc(p)) => p.call(&[(*arg).clone()]),
            _ => Ok(RubyValue::Nil),
        }
    }
    def "delete_at" (recv, arg) {
        check_frozen(rary, recv)?;
        let i = arg_int!(arg);
        let handle = rary;
        let mut guard = handle.lock();
        let n = guard.len() as i64;
        let idx = if i < 0 { i + n } else { i };
        Ok(if (0..n).contains(&idx) {
            guard.remove(idx as usize)
        } else {
            RubyValue::Nil
        })
    }
    def "insert" cfunc (recv, _index, *_objects, &_block) {
        let args = __args;
        let handle = rary;
        // The frozen check comes FIRST, before the index is coerced --
        // `rb_ary_modify_check` sits at the top of every mutator, so a frozen
        // receiver is a FrozenError whatever the index turns out to be.
        check_frozen(handle, recv)?;
        let orig = arg_int!(args, 0);
        if args.len() == 1 {
            return Ok(recv.clone());
        }
        let mut guard = handle.lock();
        let n = guard.len() as i64;
        let at = if orig < 0 { orig + n + 1 } else { orig };
        if at < 0 {
            return Err(index_error!("index {orig} too small for array; minimum: {}", -n - 1));
        }
        let at = at as usize;
        // An index past the end pads the gap with nils (CRuby's rule), rather
        // than clamping the insertion to the current length.
        if at as i64 > ARY_MAX_SIZE - args.len() as i64 {
            return Err(index_error!("index {at} too big"));
        }
        if at > guard.len() {
            guard.resize(at, RubyValue::Nil);
        }
        for (offset, v) in args[1..].iter().enumerate() {
            guard.insert(at + offset, v.clone());
        }
        drop(guard);
        Ok(recv.clone())
    }
    def "zip"(recv, *args, &block) {
        let base = rary.lock().clone();
        // CRuby's `take_items`: each source through `rb_check_array_type`
        // (`to_ary` ducks accepted); a non-convertible source falls back to
        // iterating its own `each` (a Range, an Enumerator), and only a
        // source with no `each` at all raises the respond-to shape.
        let others: Vec<Vec<RubyValue>> = args
            .iter()
            .map(|a| match convert::check_to_ary(a)? {
                Some(RubyValue::Array(x)) => Ok(x.lock().to_vec()),
                _ => take_items_via_each(a, base.len()),
            })
            .collect::<Result<_, _>>()?;
        let out = base
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut row = vec![e.clone()];
                for o in &others {
                    row.push(o.get(i).cloned().unwrap_or(RubyValue::Nil));
                }
                RubyValue::Array(crate::array_new(row))
            })
            .collect();
        // The BLOCK form yields each row and answers nil, rather than
        // building the result array at all -- real Ruby's own rule
        // (`[1,2].zip([3,4]) { |r| }` is nil, oracle-checked).
        if let Some(b) = block {
            for row in out {
                b.as_proc_unchecked().call(&[row])?;
            }
            return Ok(RubyValue::Nil);
        }
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "rotate"(recv, by?) {
        let by = match by {
            None => 1,
            Some(v) => arg_int!(v),
        };
        let mut out = rary.lock().to_vec();
        if !out.is_empty() {
            let n = out.len() as i64;
            let by = by.rem_euclid(n) as usize;
            out.rotate_left(by);
        }
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    // `values_at(0, 2, -1)` / `values_at(0..1, 3..)` -- each argument is an
    // index OR a range of them, and an out-of-bounds index contributes nil
    // rather than being skipped.
    //
    // A range past the end still contributes one entry PER INDEX it names,
    // which is the non-obvious part: on a 5-element array,
    // `values_at(3..9)` is `[4, 5, nil, nil, nil, nil, nil]` (7 entries,
    // for indices 3..9) -- oracle-verified. So the range is expanded to its
    // indices and each looked up exactly as a bare Int index would be,
    // rather than being clamped to the array like `arr[3..9]` slicing is.
    def "values_at"(recv, *args, &_block) {
        let items = rary.lock().clone();
        let n = items.len() as i64;
        let at = |i: i64| {
            let idx = if i < 0 { i + n } else { i };
            if (0..n).contains(&idx) {
                items[idx as usize].clone()
            } else {
                RubyValue::Nil
            }
        };
        let mut out = Vec::new();
        for a in args {
            if !matches!(a, RubyValue::Int(_))
                && let Some(range) = range_payload(a)
            {
                let Some((start, len)) = range_span(&range, n, SpanEnd::Open)? else {
                    return Err(range_out_of(a));
                };
                out.extend((start..start + len).map(at));
            } else {
                out.push(at(convert::to_index(a)?));
            }
        }
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    def "at" (recv, arg) {
        let i = arg_int!(arg);
        Ok(crate::array_get(rary, i))
    }
    // `fill` writes a contiguous span, optionally growing the array.
    // Value form: `fill(obj[, start[, length]])`. Block form:
    // `fill([start[, length]]) { |i| }` -- the block maps each index to its
    // value. `start` is end-relative when negative; with no `length` the
    // span runs to the current end (so a `start` past the end is a no-op);
    // with `length`, `start + length` may extend past the end, back-filling
    // any gap with nil.
    def "fill"(recv, *args, &block) {
        let handle = rary;
        check_frozen(handle, recv)?;
        let cur_len = handle.lock().len() as i64;
        // With a block the whole list is the span; without one the first
        // argument is the fill VALUE and the rest is the span -- so the block
        // shifts the minimum by one, which no single parameter list can say.
        let (value, span): (Option<RubyValue>, &[RubyValue]) = match &block {
            Some(RubyValue::Proc(_)) => {
                crate::builtins::check_arity(args.len(), 0, Some(2))?;
                (None, args)
            }
            _ => {
                crate::builtins::check_arity(args.len(), 1, Some(3))?;
                (Some(args[0].clone()), &args[1..])
            }
        };
        // The position may be a Range (`fill(1..2) { }` / `fill(obj, 1..2)`)
        // or a `start[, length]` pair.
        let range = match span {
            [only] => range_payload(only),
            _ => None,
        };
        let (start, end) = if let Some(range) = &range {
            let (start, len) = range_span(range, cur_len, SpanEnd::Open)?
                .ok_or_else(|| range_out_of(&span[0]))?;
            (start, start + len)
        } else {
            // A nil `start`/`length` is treated as absent (CRuby's rule:
            // `[1, 2].fill(0, nil)` fills from 0, no TypeError).
            let start = match span.first() {
                None | Some(RubyValue::Nil) => 0,
                Some(v) => {
                    let s = convert::to_index(v)?;
                    if s < 0 { s + cur_len } else { s }
                }
            };
            // A negative start beyond the array's length clamps to 0 -- fill
            // never raises here, unlike the `arr[i]=` assignment forms.
            let start = start.max(0);
            let end = match span.get(1) {
                None | Some(RubyValue::Nil) => cur_len,
                Some(v) => start.saturating_add(convert::to_index(v)?.max(0)),
            };
            (start, end)
        };
        if start < end && end > ARY_MAX_SIZE {
            return Err(arg_error!("argument too big"));
        }
        if end > cur_len {
            handle.lock().resize(end as usize, RubyValue::Nil);
        }
        for i in start..end {
            let v = match (&value, &block) {
                (Some(obj), _) => obj.clone(),
                // Compute the block's value WITHOUT holding the array lock --
                // the block may itself touch the array.
                (None, Some(RubyValue::Proc(p))) => p.call(&[RubyValue::Int(i)])?,
                _ => unreachable!("fill has either a value or a block"),
            };
            handle.lock()[i as usize] = v;
        }
        Ok(recv.clone())
    }
    def "clear" (recv) {
        check_frozen(rary, recv)?;
        rary.lock().clear();
        Ok(recv.clone())
    }
    def "replace" (recv, arg) {
        check_frozen(rary, recv)?;
        let other = &convert::to_rary(arg)?;
        let new_items = other.lock().clone();
        *rary.lock() = new_items;
        Ok(recv.clone())
    }
    // ruby's `rb_ary_initialize`, as the real private row: `Array.new`'s
    // whole surface applied IN PLACE, so `[].send(:initialize, 2, 0)` is
    // `[0, 0]` and a subclass `super` re-seeds the same storage.
    private def "initialize"(recv, size?, fill?, &block) {
        check_frozen(rary, recv)?;
        initialize_into(rary, size, fill, block.as_ref())?;
        Ok(recv.clone())
    }
    // `initialize_copy` IS `replace` in CRuby (`rb_ary_replace` backs both).
    private def "initialize_copy"(recv, other) {
        check_frozen(rary, recv)?;
        let other = &convert::to_rary(other)?;
        let new_items = other.lock().clone();
        *rary.lock() = new_items;
        Ok(recv.clone())
    }
    // `sort` with rb_cmp or a comparator block; `sort!` in place.
    def "sort" (recv, &block) {
        let mut items = rary.lock().to_vec();
        sort_items(&mut items, &block)?;
        Ok(RubyValue::Array(crate::array_new(items)))
    }
    def "sort!" (recv, &block) {
        check_frozen(rary, recv)?;
        let mut items = rary.lock().to_vec();
        sort_items(&mut items, &block)?;
        *rary.lock() = items.into();
        Ok(recv.clone())
    }
    def "map!" | "collect!" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        check_frozen(rary, recv)?;
        // One slot at a time, live: what the block already answered stays
        // when it raises or breaks, and an appended tail is mapped too.
        let mut i = 0usize;
        loop {
            let Some(e) = rary.lock().get(i).cloned() else {
                return Ok(recv.clone());
            };
            let mapped = p.call(&[e])?;
            check_frozen(rary, recv)?;
            crate::array_set(rary, i as i64, mapped);
            i += 1;
        }
    }
    // In-place filters: self when anything changed, nil otherwise (real
    // Ruby's contract).
    def "select!" | "filter!" (recv, &block) {
        in_place_filter(recv, __RUBY_METHOD, block, true)
    }
    def "reject!" (recv, &block) {
        in_place_filter(recv, "reject!", block, false)
    }
    // keep_if/delete_if return SELF (not self-or-nil), so their blockless
    // Enumerator must short-circuit before the self return.
    def "keep_if" (recv, &block) {
        if !matches!(block, Some(RubyValue::Proc(_))) {
            return Ok(crate::builtins::enumerator::enumerator_for(recv, "keep_if", &[]));
        }
        in_place_filter(recv, "keep_if", block, true)?;
        Ok(recv.clone())
    }
    def "delete_if" (recv, &block) {
        if !matches!(block, Some(RubyValue::Proc(_))) {
            return Ok(crate::builtins::enumerator::enumerator_for(recv, "delete_if", &[]));
        }
        in_place_filter(recv, "delete_if", block, false)?;
        Ok(recv.clone())
    }
    // `sample` answers ONE random element (nil when empty); `sample(n)` an
    // ARRAY of up to n DISTINCT elements (a partial Fisher-Yates shuffle).
    // Shares Kernel#rand's generator, which `srand` reseeds.
    // A `random:` keyword supplies the RNG (a Random-like object responding to
    // `rand`); without it the shared PRNG is used.
    ruby def "sample"(recv, n?, random:?) {
        let items = rary.lock().clone();
        let len = items.len();
        let Some(v) = n else {
            return Ok(if len == 0 {
                RubyValue::Nil
            } else {
                items[rand_below(&random, len)?].clone()
            });
        };
        // `sample`'s own negative message, checked AFTER conversion (so
        // `sample(-2.9)` truncates first, then complains) -- oracle shape.
        let n = convert::to_index(v)?;
        if n < 0 {
            return Err(arg_error!("negative sample number"));
        }
        // Ruby draws once per pick, over a range that narrows by one each
        // time, and has two ways of turning that draw into a distinct index.
        // Up to ten picks it keeps them in a small sorted list and shifts the
        // draw past every index already taken; past that it runs a VIRTUAL
        // partial Fisher-Yates, reading each position through a map of where
        // an earlier swap moved it. Both are reproduced here because a
        // seeded `sample` is expected to replay ruby's own answer.
        const SORTED_PICKS_MAX: usize = 10;
        let take = (n as usize).min(len);
        let mut out = Vec::with_capacity(take);
        if take <= SORTED_PICKS_MAX {
            let mut taken: Vec<usize> = Vec::with_capacity(take);
            for i in 0..take {
                let mut j = rand_below(&random, len - i)?;
                let mut at = taken.len();
                for (pos, &t) in taken.iter().enumerate() {
                    if j < t {
                        at = pos;
                        break;
                    }
                    j += 1;
                }
                taken.insert(at, j);
                out.push(items[j].clone());
            }
        } else {
            let mut moved: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
            for i in 0..take {
                let j = i + rand_below(&random, len - i)?;
                let from = *moved.get(&i).unwrap_or(&i);
                let read = *moved.get(&j).unwrap_or(&j);
                moved.insert(j, from);
                out.push(items[read].clone());
            }
        }
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    ruby def "shuffle"(recv, random:?) {
        let mut items = rary.lock().to_vec();
        // Fisher-Yates, top down, exactly as ruby walks it.
        for i in (1..items.len()).rev() {
            let j = rand_below(&random, i + 1)?;
            items.swap(i, j);
        }
        Ok(RubyValue::Array(crate::array_new(items)))
    }
    ruby def "pack"(recv, fmt, buffer:?) {
        let fmt = crate::builtins::arg_str!(fmt);
        let elems = rary.lock().to_vec();
        crate::builtins::pack::pack(&elems, &fmt, buffer.as_ref())
    }
    // With a block, each element is MAPPED to its pair first -- an Array
    // yields one value per element, so the block sees the element itself
    // (`[[1, 2]].to_h { |pair| }` gets `[1, 2]`; `{ |a, b| }` auto-splats).
    def "to_h" (recv, &block) {
        let pairs = crate::builtins::enumerable::to_h_pairs_live(rary, &block)?;
        Ok(RubyValue::Hash(crate::hash_new(pairs)))
    }
    def "each" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        // Live view, one lock round-trip per element: appending from inside
        // the block iterates the appended tail and shrinking stops early --
        // CRuby's own rule -- with no whole-Vec snapshot per call (which
        // would make every Enumerable method driving `each` quadratic in a
        // loop). The lock is never held across the block call.
        let arr = rary;
        let mut i = 0usize;
        loop {
            let e = {
                let guard = arr.lock();
                match guard.get(i) {
                    Some(e) => e.clone(),
                    None => break,
                }
            };
            p.call(&[e])?;
            i += 1;
        }
        Ok(recv.clone())
    }
    def "each_index" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        let mut i = 0i64;
        while i < crate::array_len(rary) {
            p.call(&[RubyValue::Int(i)])?;
            i += 1;
        }
        Ok(recv.clone())
    }
    // `combination(n)`/`permutation(n)`: the block form yields each tuple
    // and answers the receiver; the blockless form answers an Enumerator
    // (`block_or_enum!`), which is what makes the idiomatic
    // `.combination(2).to_a` work.
    //
    // Ruby's own edge cases, oracle-verified, and the reason the bounds
    // aren't just `n > len => empty`:
    //   [1,2,3].combination(0) => [[]]   -- ONE empty tuple, not none
    //   [1,2,3].combination(4) => []
    //   [1,2].permutation      => the FULL-length permutations (no arg)
    def "combination"(recv, n, &block) {
        let p = block_or_enum!(recv, __args, block);
        let n = arg_int!(n);
        let items = rary.lock().clone();
        for tuple in combinations_of(&items, n) {
            p.call(&[RubyValue::Array(crate::array_new(tuple))])?;
        }
        Ok(recv.clone())
    }
    def "permutation"(recv, n?, &block) {
        let p = block_or_enum!(recv, __args, block);
        let items = rary.lock().clone();
        // No argument means the receiver's own length.
        let n = match n {
            None | Some(RubyValue::Nil) => items.len() as i64,
            Some(v) => arg_int!(v),
        };
        for tuple in permutations_of(&items, n) {
            p.call(&[RubyValue::Array(crate::array_new(tuple))])?;
        }
        Ok(recv.clone())
    }
    // The with-repetition siblings: `repeated_permutation` is `items`^n
    // (order matters, repeats allowed); `repeated_combination` is the
    // non-decreasing multisets. Both take a required length and yield tuples
    // (or return an Enumerator without a block).
    def "repeated_permutation"(recv, n, &block) {
        // The Enumerator comes FIRST, exactly as `RETURN_SIZED_ENUMERATOR`
        // does, so a blockless call DEFERS the argument check to iteration --
        // `[1].repeated_permutation("l")` answers an Enumerator that prints
        // the bad argument, and only raises when driven.
        let p = block_or_enum!(recv, __args, block);
        let n = arg_int!(n);
        let items = rary.lock().clone();
        for tuple in repeated_permutations_of(&items, n) {
            p.call(&[RubyValue::Array(crate::array_new(tuple))])?;
        }
        Ok(recv.clone())
    }
    def "repeated_combination"(recv, n, &block) {
        let p = block_or_enum!(recv, __args, block);
        let n = arg_int!(n);
        let items = rary.lock().clone();
        for tuple in repeated_combinations_of(&items, n) {
            p.call(&[RubyValue::Array(crate::array_new(tuple))])?;
        }
        Ok(recv.clone())
    }
    // `intersect?(other)` -- do the two arrays share any element? (uses the
    // same `rb_eq` membership as `&`/`intersection`, no result array built).
    def "intersect?" (recv, arg) {
        let theirs = crate::collections::array_snapshot(&convert::to_rary(arg)?);
        let mine = crate::collections::array_snapshot(rary);
        let small = mine.len() <= SMALL_SET && theirs.len() <= SMALL_SET;
        // The table is made of the shorter list.
        let (listed, walked) = if small || mine.len() > theirs.len() {
            (&theirs, &mine)
        } else {
            (&mine, &theirs)
        };
        let listed = Members::of(listed, small);
        for e in walked {
            if listed.hold(e)? {
                return Ok(RubyValue::Bool(true));
            }
        }
        Ok(RubyValue::Bool(false))
    }
    // No `chain` row: ruby owns it on Enumerable alone, and the body here was
    // byte-identical to Enumerable's, so the ancestry reaches the same code.
    // `compact!` drops nils in place, answering `nil` when there were none
    // (CRuby's destructive-form convention); `rotate!` rotates in place and
    // always answers the receiver.
    def "compact!" (recv) {
        let handle = rary;
        check_frozen(handle, recv)?;
        let before = handle.lock().len();
        let kept: Vec<RubyValue> = handle
            .lock()
            .iter()
            .filter(|e| !matches!(e, RubyValue::Nil))
            .cloned()
            .collect();
        if kept.len() == before {
            return Ok(RubyValue::Nil);
        }
        *handle.lock() = kept.into();
        Ok(recv.clone())
    }
    def "rotate!"(recv, count?) {
        check_frozen(rary, recv)?;
        let n = match count {
            None => 1,
            Some(v) => arg_int!(v),
        };
        let handle = rary;
        let mut items = handle.lock().clone();
        let len = items.len();
        if len > 0 {
            let shift = n.rem_euclid(len as i64) as usize;
            items.rotate_left(shift);
        }
        *handle.lock() = items;
        Ok(recv.clone())
    }
    // Pattern-matching / implicit-conversion hooks: an Array deconstructs to
    // and converts as itself.
    def "deconstruct" | "to_ary" (recv) {
        Ok(recv.clone())
    }
    // In-place Fisher-Yates shuffle (mirrors `shuffle` but writes back and
    // answers the receiver).
    ruby def "shuffle!"(recv, random:?) {
        let handle = rary;
        check_frozen(handle, recv)?;
        let mut items = handle.lock().clone();
        for i in (1..items.len()).rev() {
            let j = rand_below(&random, i + 1)?;
            items.swap(i, j);
        }
        *handle.lock() = items;
        Ok(recv.clone())
    }
    // `cycle(n)` repeats the whole array n times; `cycle` with no argument
    // repeats FOREVER (so it only terminates via `break`) -- that infinite
    // form is why this can't just materialize the repeated array.
    // `cycle(0)`/`cycle(-1)` yield nothing at all.
    def "cycle"(recv, count?, &block) {
        let p = block_or_enum!(recv, __args, block);
        let mut remaining = match count {
            None | Some(RubyValue::Nil) => i64::MAX,
            Some(v) => arg_int!(v),
        };
        let forever = remaining == i64::MAX;
        // Live, and it ends when the block empties the receiver.
        while remaining > 0 && crate::array_len(rary) > 0 {
            let mut i = 0usize;
            while let Some(e) = { rary.lock().get(i).cloned() } {
                p.call(std::slice::from_ref(&e))?;
                i += 1;
            }
            if !forever {
                remaining -= 1;
            }
        }
        Ok(RubyValue::Nil)
    }
    // `bsearch`/`bsearch_index` in FIND-MINIMUM mode: the block answers
    // true/false and the array must be sorted so that every false precedes
    // every true; the answer is the first true (`nil` if there is none).
    // CRuby also has a find-any mode (the block answering an Integer);
    // that's a documented gap -- a numeric block result raises rather than
    // silently treating it as truthy and answering the wrong element.
    // Blockless answers an Enumerator, as every `RETURN_ENUMERATOR` row does --
    // it was raising `no block given (yield)` instead.
    def "bsearch" (recv, &block) {
        let p = block_or_enum!(recv, __args, block);
        let items = rary.lock().clone();
        Ok(match bsearch_find(&items, Some(RubyValue::Proc(p)))? {
            Some(i) => items[i].clone(),
            None => RubyValue::Nil,
        })
    }
    def "bsearch_index" (recv, &block) {
        let p = block_or_enum!(recv, __args, block);
        let items = rary.lock().clone();
        Ok(match bsearch_find(&items, Some(RubyValue::Proc(p)))? {
            Some(i) => RubyValue::Int(i as i64),
            None => RubyValue::Nil,
        })
    }
    // `flatten!`/`sort_by!`: the bang forms mutate in place. `flatten!`
    // answers nil when NOTHING changed (Ruby's convention for the
    // destructive forms); `sort_by!` always answers the receiver.
    def "flatten!"(recv, depth?) {
        let depth = match depth {
            None | Some(RubyValue::Nil) => -1,
            Some(v) => arg_int!(v),
        };
        let cell = rary;
        check_frozen(cell, recv)?;
        let before = cell.lock().clone();
        let after = flatten_to_depth(&before, depth)?;
        if after.len() == before.len()
            && after.iter().zip(before.iter()).all(|(a, b)| a.rb_eq(b))
        {
            return Ok(RubyValue::Nil);
        }
        *cell.lock() = after.into();
        Ok(recv.clone())
    }
    def "sort_by!" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        check_frozen(rary, recv)?;
        let sorted = own_row!(recv, |s| enumerable::sort_by_own(s, &p))?;
        check_frozen(rary, recv)?;
        *rary.lock() = sorted.into();
        Ok(recv.clone())
    }

    // ---- rows ruby OWNS on Array while the body lives on an ancestor.
    //
    // Declaring them here changes `.owner` and `instance_methods(false)` and
    // NOTHING else: each one calls the very row it would otherwise have
    // inherited, so the two can never drift apart. The parameter lists are
    // the oracle's, which is why some take a splat where the ancestor's
    // signature is narrower.
    def "map" arity 0 | "collect" arity 0 (recv, *_args, &block) { own_row!(recv, |s| enumerable::map_own(s, __args, block, __RUBY_METHOD)) }
    def "select" arity 0 | "filter" arity 0 (recv, *_args, &block) { own_row!(recv, |s| enumerable::select(s, __args, block, true, __RUBY_METHOD)) }
    def "reject" arity 0 (recv, *_args, &block) { own_row!(recv, |s| enumerable::select(s, __args, block, false, __RUBY_METHOD)) }
    def "find" | "detect" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::find_own(s, __args, block, __RUBY_METHOD)) }
    def "all?" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::any_all(s, __args, block, enumerable::Quantifier::All)) }
    def "any?" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::any_all(s, __args, block, enumerable::Quantifier::Any)) }
    def "none?" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::any_all(s, __args, block, enumerable::Quantifier::None)) }
    def "one?" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::any_all(s, __args, block, enumerable::Quantifier::One)) }
    def "count" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::count_own(s, __args, block)) }
    def "sum" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::sum_own(s, __args, block)) }
    def "max" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::min_max(s, __args, block, false)) }
    def "min" cfunc (recv, *_args, &block) { own_row!(recv, |s| enumerable::min_max(s, __args, block, true)) }
    def "minmax" arity 0 (recv, *_args, &block) { own_row!(recv, |s| enumerable::minmax_own(s, __args, block)) }
    def "take" arity 1 (recv, *_args, &_block) { own_row!(recv, |s| enumerable::take_drop(s, __args, true)) }
    def "drop" arity 1 (recv, *_args, &_block) { own_row!(recv, |s| enumerable::take_drop(s, __args, false)) }
    def "take_while" arity 0 (recv, *_args, &block) { own_row!(recv, |s| enumerable::take_while_own(s, __args, block)) }
    def "drop_while" arity 0 (recv, *_args, &block) { own_row!(recv, |s| enumerable::drop_while_own(s, __args, block)) }
    def "reverse_each" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        // Live from the right: an array the block shortens carries on from
        // its new end.
        let mut i = rary.lock().len();
        while i > 0 {
            i -= 1;
            let Some(e) = rary.lock().get(i).cloned() else {
                i = rary.lock().len();
                continue;
            };
            p.call(std::slice::from_ref(&e))?;
        }
        Ok(recv.clone())
    }
    def "freeze"(recv) { inherited_row!(kernel, "freeze", recv, __args, None) }
    def "hash"(recv) { inherited_row!(kernel, "hash", recv, __args, None) }
    def "inspect"(recv) { Ok(RubyValue::Str(crate::string_new(recv.structural_inspect()?))) }
    // NOT an alias of `#inspect`: `Complex`, `Rational` and `Regexp` all
    // spell the two differently, so each goes to its own Kernel row.
    def "to_s"(recv) { Ok(RubyValue::Str(crate::string_new(recv.structural_to_s()?))) }
}

/// CRuby's `SMALL_ARRAY_LEN`: up to this many elements the set operations
/// compare with `eql?` alone and never ask for a `hash`.
const SMALL_SET: usize = 16;

/// One side of a set operation: a list walked with `eql?`, or a table.
enum Members<'a> {
    Few(&'a [RubyValue]),
    Many(crate::FSet<crate::collections::HashKey>),
}

impl<'a> Members<'a> {
    fn of(items: &'a [RubyValue], small: bool) -> Members<'a> {
        if small {
            Members::Few(items)
        } else {
            Members::Many(crate::collections::eql_key_set(items))
        }
    }

    fn hold(&self, v: &RubyValue) -> Result<bool, crate::Signal> {
        match self {
            Members::Few(items) => holds_eql(items, v),
            Members::Many(keys) => Ok(keys.contains(&crate::collections::hash_key(v))),
        }
    }
}

/// `rb_ary_includes_by_eql`: `v` is asked, and the list's elements are what it
/// is asked about.
fn holds_eql(items: &[RubyValue], v: &RubyValue) -> Result<bool, crate::Signal> {
    for e in items {
        if deep_eql(v, e)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `rb_ary_and`: what both lists hold, once each, in the first one's order.
fn common(mine: &[RubyValue], theirs: &[RubyValue]) -> Result<Vec<RubyValue>, crate::Signal> {
    let mut out: Vec<RubyValue> = Vec::new();
    if mine.is_empty() || theirs.is_empty() {
        return Ok(out);
    }
    if mine.len() <= SMALL_SET && theirs.len() <= SMALL_SET {
        for e in mine {
            if holds_eql(theirs, e)? && !holds_eql(&out, e)? {
                out.push(e.clone());
            }
        }
        return Ok(out);
    }
    let mut left = crate::collections::eql_key_set(theirs);
    out.extend(
        mine.iter()
            .filter(|e| left.remove(&crate::collections::hash_key(e)))
            .cloned(),
    );
    Ok(out)
}

/// `rb_ary_difference_multi`: the elements of `mine` that none of `others`
/// holds, repeats kept.
fn without(
    mine: Vec<RubyValue>,
    others: &[Vec<RubyValue>],
) -> Result<Vec<RubyValue>, crate::Signal> {
    let few = mine.len() <= SMALL_SET;
    let others: Vec<Members<'_>> = others
        .iter()
        .map(|o| Members::of(o, few || o.len() <= SMALL_SET))
        .collect();
    let mut out = Vec::new();
    'next: for e in mine {
        for o in &others {
            if o.hold(&e)? {
                continue 'next;
            }
        }
        out.push(e);
    }
    Ok(out)
}

/// Coerces every argument of a variadic set op (`union`/`intersection`/
/// `difference`) to its element vector through the `to_ary` protocol.
fn set_op_args(args: &[RubyValue]) -> Result<Vec<Vec<RubyValue>>, crate::Signal> {
    args.iter()
        .map(|a| Ok(convert::to_rary(a)?.lock().to_vec()))
        .collect()
}

/// The uniq'd concatenation `self ++ others...`, first occurrence winning --
/// shared by `|` (binary) and `union` (variadic).
fn union_of(
    recv: &crate::collections::RArray,
    others: &[Vec<RubyValue>],
) -> Result<Vec<RubyValue>, crate::Signal> {
    let mine = crate::collections::array_snapshot(recv);
    let total = mine.len() + others.iter().map(Vec::len).sum::<usize>();
    let all = mine.into_iter().chain(others.iter().flatten().cloned());
    let mut out: Vec<RubyValue> = Vec::new();
    if total <= SMALL_SET {
        for e in all {
            if !holds_eql(&out, &e)? {
                out.push(e);
            }
        }
        return Ok(out);
    }
    let mut seen = crate::FSet::default();
    out.extend(all.filter(|e| seen.insert(crate::collections::hash_key(e))));
    Ok(out)
}

/// A random index in `0..bound`, from the supplied RNG (`random.rand(bound)`)
/// or the shared PRNG. `bound` is assumed nonzero by the callers.
fn rand_below(random: &Option<RubyValue>, bound: usize) -> Result<usize, crate::Signal> {
    match random {
        Some(rng) => {
            let r = crate::dispatch::send_value(
                rng,
                crate::Symbol::intern("rand"),
                &[RubyValue::Int(bound as i64)],
                None,
            )?;
            // CRuby's `rb_random_ulong_limited`: a generator that leaves the
            // range is refused, never wrapped back into it.
            let r = convert::to_index(&r)?;
            if r < 0 {
                return Err(crate::builtins::range_error!("random number too small {r}"));
            }
            if r >= bound as i64 {
                return Err(crate::builtins::range_error!("random number too big {r}"));
            }
            Ok(r as usize)
        }
        None => Ok(crate::builtins::kernel::prng_limited(bound as u64 - 1) as usize),
    }
}

/// Raise `FrozenError` if `recv` (an Array) is frozen -- the guard every
/// mutating method runs before touching its storage.
#[inline]
fn check_frozen(
    handle: &crate::collections::RArray,
    recv: &RubyValue,
) -> Result<(), crate::Signal> {
    if handle.is_frozen() {
        return Err(frozen_array_error(recv));
    }
    Ok(())
}

#[cold]
fn frozen_array_error(recv: &RubyValue) -> crate::Signal {
    crate::builtins::frozen_refusal(recv)
}

/// The typed-receiver fast-path cores for the bare mutators
/// (`codegen`'s `try_collection_dispatch`): the same
/// frozen-check-then-mutate the builtin defs run, minus the dispatch and
/// argument plumbing. Each mirrors its def's no-count branch exactly.
pub fn array_push_checked(
    arr: &crate::collections::RArray,
    value: RubyValue,
) -> Result<RubyValue, crate::Signal> {
    check_frozen_handle(arr)?;
    Ok(crate::array_push(arr, value))
}

/// The `[]=` row's scalar-Int branch exactly: frozen check FIRST
/// (CRuby's `rb_ary_modify_check` order), nil-pad growth, and the
/// too-small-negative `IndexError` with the row's own wording. The
/// expression's value is `v` as written.
pub fn array_aset_int_checked(
    arr: &crate::collections::RArray,
    recv: &RubyValue,
    i: i64,
    v: &RubyValue,
) -> Result<RubyValue, crate::Signal> {
    if arr.is_frozen() {
        return Err(frozen_array_error(recv));
    }
    if crate::array_set(arr, i, v.clone()) {
        Ok(v.clone())
    } else {
        Err(index_error!(
            "index {i} too small for array; minimum: {}",
            -crate::array_len(arr)
        ))
    }
}

pub fn array_pop_checked(arr: &crate::collections::RArray) -> Result<RubyValue, crate::Signal> {
    check_frozen_handle(arr)?;
    Ok(arr.lock().pop().unwrap_or(RubyValue::Nil))
}

pub fn array_shift_checked(arr: &crate::collections::RArray) -> Result<RubyValue, crate::Signal> {
    check_frozen_handle(arr)?;
    Ok(arr.lock().shift().unwrap_or(RubyValue::Nil))
}

/// [`check_frozen`] for callers that hold only the handle: the receiver
/// `RubyValue` (an `Arc` clone) is materialized in the COLD arm only --
/// building it eagerly put an atomic refcount round-trip on every push/pop/
/// shift fast path, which is exactly the traffic `bm_so_lists` drowns in.
#[inline]
fn check_frozen_handle(arr: &crate::collections::RArray) -> Result<(), crate::Signal> {
    if arr.is_frozen() {
        return Err(frozen_array_error(&RubyValue::Array(arr.clone())));
    }
    Ok(())
}

/// `Array#join`'s body: appends each element's bytes to `out`, separated by
/// `sep`, and flattens nested arrays recursively under that same separator --
/// `[1, [2, 3]].join("-")` gives `"1-2-3"`.
///
/// Byte-faithful: a String element contributes its own bytes under its own
/// encoding, and only a non-String goes through `to_s`.
/// CRuby's `rb_ary_join` message for an array that contains itself.
fn recursive_join_error() -> crate::Signal {
    crate::dispatch::raise_error("ArgumentError", "recursive array join".to_string())
}

fn join_into(
    out: &mut crate::enc::StrBuf,
    elems: &[RubyValue],
    sep: Option<&crate::enc::StrBuf>,
    seen: &mut crate::value::recursion::Visited,
) -> Result<(), crate::Signal> {
    for (i, e) in elems.iter().enumerate() {
        if i > 0
            && let Some(sep) = sep
        {
            push_or_raise(out, sep)?;
        }
        match e {
            RubyValue::Array(inner) => {
                // The clone is HOISTED out of the recursive call's argument
                // list. Held there, the receiver's lock was still taken when
                // the nested join re-entered it -- which is the abort, and is
                // the soundness half of this fix rather than the guard.
                let nested = inner.lock().clone();
                seen.with(e, |seen| join_into(out, &nested, sep, seen))
                    .unwrap_or_else(|| Err(recursive_join_error()))?;
            }
            RubyValue::Str(s) => {
                let part = s.lock().clone();
                push_first_or_raise(out, &part, i == 0)?;
            }
            // An object joins as the first of these it answers: `to_str`,
            // `to_ary` (joined in turn), `to_s`.
            other @ RubyValue::Object(_) => {
                if let Some(text) = convert::check_to_str(other)? {
                    let part = convert::to_rstr(&text)?.lock().clone();
                    push_first_or_raise(out, &part, i == 0)?;
                } else if let Some(RubyValue::Array(inner)) = convert::check_to_ary(other)? {
                    let nested = inner.lock().clone();
                    let key = RubyValue::Array(inner);
                    seen.with(&key, |seen| join_into(out, &nested, sep, seen))
                        .unwrap_or_else(|| Err(recursive_join_error()))?;
                } else {
                    let to_s = crate::symbol::wk::to_s();
                    let part = match crate::dispatch::send_value(other, to_s, &[], None)? {
                        RubyValue::Str(s) => s.lock().clone(),
                        _ => crate::string_new(crate::value::default_to_s(other)?)
                            .lock()
                            .clone(),
                    };
                    push_first_or_raise(out, &part, i == 0)?;
                }
            }
            other => {
                let text = crate::string_new(other.to_display_string());
                let text = text.lock().clone();
                push_or_raise(out, &text)?;
            }
        }
    }
    Ok(())
}

/// [`push_or_raise`], where the FIRST String of the walk also gives the result
/// its encoding (`rb_enc_copy` in `rb_ary_join`), so joining only US-ASCII
/// strings answers US-ASCII.
fn push_first_or_raise(
    out: &mut crate::enc::StrBuf,
    part: &crate::enc::StrBuf,
    first: bool,
) -> Result<(), crate::Signal> {
    if first && out.bytes().is_empty() {
        *out = part.clone();
        return Ok(());
    }
    push_or_raise(out, part)
}

fn push_or_raise(
    out: &mut crate::enc::StrBuf,
    part: &crate::enc::StrBuf,
) -> Result<(), crate::Signal> {
    out.push_buf(part).map_err(|_| {
        crate::dispatch::raise_error(
            "Encoding::CompatibilityError",
            format!(
                "incompatible character encodings: {} and {}",
                out.encoding().inspect_name(),
                part.encoding().inspect_name()
            ),
        )
    })
}

/// `eql?` between any two values, walking into Arrays: the same
/// length and every pair `eql?`. An object answers with its own `eql?`; a user
/// object that defines only `==` is `eql?` to itself alone. A pair already being
/// compared further up counts as equal, so two self-containing arrays of one
/// shape agree.
fn deep_eql(a: &RubyValue, b: &RubyValue) -> Result<bool, crate::Signal> {
    let (x, y) = match (a, b) {
        (RubyValue::Int(x), RubyValue::Int(y)) => return Ok(x == y),
        (RubyValue::Symbol(x), RubyValue::Symbol(y)) => return Ok(x == y),
        (RubyValue::Array(x), RubyValue::Array(y)) => (x, y),
        (RubyValue::Object(_), _) => {
            if crate::builtins::basic_object::value_identity(a, b) {
                return Ok(true);
            }
            let eql = crate::Symbol::intern("eql?");
            return Ok(
                crate::dispatch::send_value(a, eql, std::slice::from_ref(b), None)?.truthy(),
            );
        }
        _ => return Ok(crate::collections::hash_key(a) == crate::collections::hash_key(b)),
    };
    if std::sync::Arc::ptr_eq(x, y) {
        return Ok(true);
    }
    // Sequential snapshots -- a tuple `(x.lock().., y.lock()..)` keeps BOTH
    // guards alive to the end of the statement, and two threads running
    // `a.eql?(b)` / `b.eql?(a)` in parallel would deadlock on the opposite
    // lock orders.
    let xs = x.lock().clone();
    let ys = y.lock().clone();
    if xs.len() != ys.len() {
        return Ok(false);
    }
    crate::builtins::rstruct::comparing(a, b, || {
        for (p, q) in xs.iter().zip(ys.iter()) {
            if !deep_eql(p, q)? {
                return Ok(false);
            }
        }
        Ok(true)
    })
}

/// Shared `uniq`/`uniq!` dedup, keeping the FIRST element of each group. With
/// no block, groups by the element's own `eql?`/`hash` (so `[1.0, 1]` keeps
/// both). With a block, groups by the block's return value instead, comparing
/// those keys by `eql?`/`hash` -- CRuby's `rb_ary_uniq` semantics.
fn uniq_dedup(
    arr: &crate::collections::RArray,
    block: Option<&RubyValue>,
) -> Result<Vec<RubyValue>, crate::Signal> {
    // One element has nothing to repeat, so it is not even hashed.
    if arr.lock().len() <= 1 {
        return Ok(arr.lock().to_vec());
    }
    let mut seen = crate::FSet::default();
    let mut out: Vec<RubyValue> = Vec::new();
    let mut i = 0usize;
    while let Some(e) = { arr.lock().get(i).cloned() } {
        let key = match block {
            Some(b) => {
                crate::collections::hash_key(&b.as_proc_unchecked().call(std::slice::from_ref(&e))?)
            }
            None => crate::collections::hash_key(&e),
        };
        if seen.insert(key) {
            out.push(e);
        }
        i += 1;
    }
    Ok(out)
}

/// `assoc` (`at == 0`) and `rassoc` (`at == 1`): the first element that is an
/// Array -- or converts to one -- whose `at`th value `==` the key.
fn assoc_by(
    arr: &crate::collections::RArray,
    at: usize,
    key: &RubyValue,
) -> Result<RubyValue, crate::Signal> {
    // Snapshot before locking any element: an element can BE the receiver
    // (`a = [1]; a << a`), and taking `inner`'s guard while the receiver's is
    // still held deadlocks a non-reentrant Mutex.
    for e in crate::collections::array_snapshot(arr) {
        let Some(RubyValue::Array(inner)) = convert::check_to_ary(&e)? else {
            continue;
        };
        // Cloned out of the guard: `rb_equal` can run a user `==`.
        let Some(v) = inner.lock().get(at).cloned() else {
            continue;
        };
        if crate::builtins::basic_object::rb_equal(&v, key)? {
            return Ok(RubyValue::Array(inner));
        }
    }
    Ok(RubyValue::Nil)
}

/// CRuby's `ARY_MAX_SIZE`: the most elements an Array may be asked to hold.
const ARY_MAX_SIZE: i64 = i64::MAX / 8;

/// An empty Vec with room for `n` elements, or ruby's NoMemoryError when the
/// machine has no such room -- `Vec::with_capacity` would end the process.
fn reserved(n: usize) -> Result<Vec<RubyValue>, crate::Signal> {
    let refused = || crate::builtins::no_memory_error!("failed to allocate memory");
    // The allocator hands out address space the machine cannot back, and the
    // fill would then be killed part way, so a request past physical memory is
    // refused here. Small ones never ask.
    if n > 1 << 24 {
        // SAFETY: `sysconf` reads a constant of the running system.
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        let physical = i128::from(pages) * i128::from(size);
        if pages > 0 && (n as i128) * (size_of::<RubyValue>() as i128) > physical {
            return Err(refused());
        }
    }
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| refused())?;
    Ok(out)
}

/// CRuby's `rb_ary_initialize`, shared by `Array.new` and the private
/// `initialize`: a lone Array (or `to_ary` object) is COPIED, otherwise the
/// argument is a size.
fn initialize_into(
    out: &crate::collections::RArray,
    size: Option<&RubyValue>,
    fill: Option<&RubyValue>,
    block: Option<&RubyValue>,
) -> Result<(), crate::Signal> {
    if block.is_some() && fill.is_some() {
        crate::builtins::warning::rb_warn("block supersedes default value argument");
    }
    if block.is_some() && size.is_none() {
        crate::builtins::warning::rb_warn("given block not used");
    }
    let size = match size {
        None => 0,
        Some(RubyValue::Int(n)) => *n,
        Some(v) => {
            if fill.is_none()
                && let Some(RubyValue::Array(a)) = convert::check_to_ary(v)?
            {
                let items = a.lock().to_vec();
                *out.lock() = items.into();
                return Ok(());
            }
            convert::to_index(v)?
        }
    };
    if size < 0 {
        return Err(arg_error!("negative array size"));
    }
    if size > ARY_MAX_SIZE {
        return Err(arg_error!("array size too big"));
    }
    if let Some(RubyValue::Proc(p)) = block {
        // Filled as it goes, so what the block already answered is there when
        // it breaks or raises.
        out.lock().clear();
        for i in 0..size {
            let v = p.call(&[RubyValue::Int(i)])?;
            crate::array_set(out, i, v);
        }
        return Ok(());
    }
    let mut items = reserved(size as usize)?;
    items.resize(size as usize, fill.cloned().unwrap_or(RubyValue::Nil));
    *out.lock() = items.into();
    Ok(())
}

/// The Range an index argument is -- itself, or the one an instance of a
/// Range SUBCLASS wraps.
fn range_payload(v: &RubyValue) -> Option<RubyValue> {
    match v {
        RubyValue::Range(_) => Some(v.clone()),
        RubyValue::Object(o) => o
            .builtin_payload()
            .filter(|p| matches!(p, RubyValue::Range(_))),
        _ => None,
    }
}

/// What [`range_span`] does with an end past the array.
#[derive(Clone, Copy, PartialEq)]
enum SpanEnd {
    /// Reading: the end stops at the array's, and a start past it is a miss.
    Clipped,
    /// Writing, or naming indices one by one: the end stands as written.
    Open,
}

/// CRuby's `rb_range_beg_len`: the `(start, length)` a Range names in an array
/// of `len`, or `None` when its start lies outside.
fn range_span(
    range: &RubyValue,
    len: i64,
    end: SpanEnd,
) -> Result<Option<(i64, i64)>, crate::Signal> {
    let RubyValue::Range(r) = range else {
        return Ok(None);
    };
    let (first, last, exclusive) = r.parts();
    let open_ended = matches!(last, None | Some(RubyValue::Nil));
    let mut start = match first {
        None | Some(RubyValue::Nil) => 0,
        Some(v) => convert::to_index(v)?,
    };
    let mut stop = match last {
        None | Some(RubyValue::Nil) => -1,
        Some(v) => convert::to_index(v)?,
    };
    if start < 0 {
        start += len;
        if start < 0 {
            return Ok(None);
        }
    }
    if stop < 0 {
        stop += len;
    }
    if !exclusive || open_ended {
        stop = stop.saturating_add(1);
    }
    if end == SpanEnd::Clipped {
        if start > len {
            return Ok(None);
        }
        stop = stop.min(len);
    }
    Ok(Some((start, (stop - start).max(0))))
}

/// `rb_range_beg_len`'s complaint, rendered with the range's own `inspect`.
fn range_out_of(range: &RubyValue) -> crate::Signal {
    crate::builtins::range_error!("{} out of range", range.inspect_string())
}

/// What `index`/`rindex` test each element with: `== needle` when a value was
/// given (a block beside it is ignored, with ruby's warning), else the block.
/// `None` when there is neither.
type ElementTest<'a> = Box<dyn Fn(&RubyValue) -> Result<bool, crate::Signal> + 'a>;

fn search_test<'a>(
    needle: Option<&'a RubyValue>,
    block: Option<&'a RubyValue>,
) -> Option<ElementTest<'a>> {
    if let Some(needle) = needle {
        if block.is_some() {
            crate::builtins::warning::rb_warn("given block not used");
        }
        return Some(Box::new(move |e| {
            crate::builtins::basic_object::rb_equal(e, needle)
        }));
    }
    let Some(RubyValue::Proc(p)) = block else {
        return None;
    };
    Some(Box::new(move |e| {
        Ok(p.call(std::slice::from_ref(e))?.truthy())
    }))
}

/// The last element `test` accepts, with its index. Live: an array the test
/// shortens carries on from its new end.
fn scan_from_the_right(
    arr: &crate::collections::RArray,
    test: impl Fn(&RubyValue) -> Result<bool, crate::Signal>,
) -> Result<Option<(usize, RubyValue)>, crate::Signal> {
    let mut i = arr.lock().len();
    while i > 0 {
        i -= 1;
        let Some(e) = arr.lock().get(i).cloned() else {
            i = arr.lock().len();
            continue;
        };
        if test(&e)? {
            return Ok(Some((i, e)));
        }
    }
    Ok(None)
}

/// Every tuple of the Cartesian product, leftmost list varying slowest.
fn each_product(
    lists: &[Vec<RubyValue>],
    mut f: impl FnMut(Vec<RubyValue>) -> Result<(), crate::Signal>,
) -> Result<(), crate::Signal> {
    if lists.iter().any(Vec::is_empty) {
        return Ok(());
    }
    let mut at = vec![0usize; lists.len()];
    loop {
        f(at.iter().zip(lists).map(|(&i, l)| l[i].clone()).collect())?;
        let Some(k) = (0..lists.len()).rev().find(|&k| at[k] + 1 < lists[k].len()) else {
            return Ok(());
        };
        at[k] += 1;
        at[k + 1..].fill(0);
    }
}

/// The optional COUNT argument of `pop(n)`/`shift(n)`/`last(n)`: `None` when
/// absent (the answer-one-element form), else the count through the
/// `to_int` protocol. A negative one is CRuby's "negative array size"
/// ArgumentError (checked after conversion, so `pop(-2.9)` truncates first).
fn count_arg(v: Option<&RubyValue>) -> Result<Option<usize>, crate::Signal> {
    let Some(v) = v else {
        return Ok(None);
    };
    let n = convert::to_index(v)?;
    if n < 0 {
        return Err(arg_error!("negative array size"));
    }
    Ok(Some(n as usize))
}

/// The INDEX of the first element the block answers truthy for, in
/// FIND-MINIMUM mode: `items` must be sorted so every false precedes every
/// true, and the search is the ordinary binary one over that boundary.
/// Shared by `bsearch` (which wants the element) and `bsearch_index`.
///
/// CRuby also has a find-any mode, selected by the block answering an
/// Integer instead of a boolean. That's a documented gap -- and it RAISES
/// rather than falling through, because a numeric result is truthy, so
/// treating it as the boolean mode would silently answer the wrong element
/// instead of failing.
/// Which of `bsearch`'s two modes the block's answer selects, and whether it
/// selects one at all.
///
/// `Some(ordering)` is the comparator protocol (find-any); `None` is
/// find-minimum, which ONLY `nil`, `true` and `false` reach. Anything else
/// is neither mode and CRuby raises rather than guessing -- a `_ => None`
/// arm made `[1, 2, 3].bsearch { "x" }` answer an element.
///
/// A NaN is numeric, so it belongs to the comparator protocol and raises a
/// comparison failure rather than driving the search upward.
///
/// One function for all four call sites: `Array#bsearch`/`#bsearch_index`
/// and `Range#bsearch`'s integer, bignum and float arms each carried their
/// own copy, and a copy is where the next divergence comes from.
pub(crate) fn bsearch_classify(r: &RubyValue) -> Result<Option<std::cmp::Ordering>, crate::Signal> {
    Ok(match r {
        RubyValue::Int(n) => Some(n.cmp(&0)),
        RubyValue::Float(f) => match f.partial_cmp(&0.0) {
            Some(o) => Some(o),
            None => return Err(crate::value::cmp_error(r, &RubyValue::Int(0))),
        },
        RubyValue::BigInt(_) | RubyValue::Rational(_) => {
            crate::builtins::numeric::num_cmp(r, &RubyValue::Int(0))
                .flatten()
                .map(|c| c.cmp(&0))
        }
        RubyValue::Nil | RubyValue::Bool(_) => None,
        other => {
            return Err(crate::builtins::type_error!(
                "wrong argument type {} (must be numeric, true, false or nil)",
                crate::builtins::class_name_of(other)
            ));
        }
    })
}

/// The shared binary search behind `bsearch`/`bsearch_index` for a sorted
/// slice, covering both CRuby modes selected by the block's return type:
///
/// * **find-minimum** (block answers a boolean/nil): the slice is partitioned
///   false-then-true; the answer is the index of the first true (`None` if
///   none), the classic lower-bound.
/// * **find-any** (block answers a Numeric, the comparator protocol): `0` is a
///   hit at that index, a negative result searches the lower half, a positive
///   result the upper half; `None` when no element answers `0`.
///
/// A single call stays in one mode (CRuby raises on a mix; the corpus never
/// does, so this simply follows whichever branch each result takes).
fn bsearch_find(
    items: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<Option<usize>, crate::Signal> {
    let p = crate::builtins::need_block!(block);
    let (mut lo, mut hi) = (0usize, items.len());
    let mut numeric_mode = false;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let r = p.call(&[items[mid].clone()])?;
        let cmp = bsearch_classify(&r)?;
        match cmp {
            Some(std::cmp::Ordering::Equal) => return Ok(Some(mid)),
            Some(std::cmp::Ordering::Less) => {
                numeric_mode = true;
                hi = mid;
            }
            Some(std::cmp::Ordering::Greater) => {
                numeric_mode = true;
                lo = mid + 1;
            }
            // Boolean/nil find-minimum mode (a NaN Float also lands here and,
            // like CRuby, never matches -- it drives the search upward).
            None if r.truthy() => hi = mid,
            None => lo = mid + 1,
        }
    }
    // find-any exhausted the range without a `0` -> nil; find-minimum answers
    // the first true (the final `lo`), if any.
    Ok(if numeric_mode {
        None
    } else {
        (lo < items.len()).then_some(lo)
    })
}

/// How many `k`-tuples `combination` and its siblings yield over `n` elements.
pub(crate) fn tuple_count(meth: &str, n: i64, k: i64) -> RubyValue {
    use num_bigint::BigInt;
    let falling = |n: i64, k: i64| (0..k).fold(BigInt::from(1), |acc, i| acc * (n - i));
    let choose = |n: i64, k: i64| {
        let k = k.min(n - k);
        if k < 0 {
            return BigInt::from(0);
        }
        (0..k).fold(BigInt::from(1), |acc, i| acc * (n - i) / (i + 1))
    };
    let count = match meth {
        _ if k < 0 => BigInt::from(0),
        "combination" => choose(n, k),
        "permutation" if k > n => BigInt::from(0),
        "permutation" => falling(n, k),
        "repeated_combination" if k == 0 => BigInt::from(1),
        "repeated_combination" => choose(n + k - 1, k),
        _ if n < 2 => BigInt::from(if k == 0 { 1 } else { n }),
        _ => BigInt::from(n).pow(u32::try_from(k).unwrap_or(u32::MAX)),
    };
    crate::builtins::integer::int_value(count)
}

/// Every `n`-element combination of `items`, in Ruby's order (indices
/// ascending, lexicographic). `n == 0` is ONE empty tuple; `n` past the
/// length, or negative, is none at all.
fn combinations_of(items: &[RubyValue], n: i64) -> Vec<Vec<RubyValue>> {
    if n < 0 || n as usize > items.len() {
        return Vec::new();
    }
    let n = n as usize;
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut out = Vec::new();
    let mut idx: Vec<usize> = (0..n).collect();
    loop {
        out.push(idx.iter().map(|&i| items[i].clone()).collect());
        // Advance the rightmost index that still has room, then repack the
        // ones after it -- the standard odometer over ascending indices.
        let Some(i) = (0..n).rev().find(|&i| idx[i] != i + items.len() - n) else {
            return out;
        };
        idx[i] += 1;
        for j in i + 1..n {
            idx[j] = idx[j - 1] + 1;
        }
    }
}

/// Every length-`n` sequence drawn from `items` WITH repetition, in Ruby's
/// order (`items` cycled fastest in the last position) -- `items`^n. `n <= 0`
/// yields the single empty tuple only when `n == 0`.
fn repeated_permutations_of(items: &[RubyValue], n: i64) -> Vec<Vec<RubyValue>> {
    if n < 0 {
        return Vec::new();
    }
    let n = n as usize;
    let mut out = vec![Vec::new()];
    for _ in 0..n {
        let mut next = Vec::with_capacity(out.len() * items.len());
        for prefix in &out {
            for e in items {
                let mut t = prefix.clone();
                t.push(e.clone());
                next.push(t);
            }
        }
        out = next;
    }
    out
}

/// Every length-`n` multiset drawn from `items` (non-decreasing index
/// sequences) -- `repeated_combination`'s order.
fn repeated_combinations_of(items: &[RubyValue], n: i64) -> Vec<Vec<RubyValue>> {
    if n < 0 || (items.is_empty() && n > 0) {
        return Vec::new();
    }
    let n = n as usize;
    let mut out = Vec::new();
    let mut idx = vec![0usize; n];
    loop {
        out.push(idx.iter().map(|&i| items[i].clone()).collect());
        // Odometer over non-decreasing indices: bump the rightmost that can
        // still grow, then flatten the tail up to its value.
        let Some(i) = (0..n).rev().find(|&i| idx[i] + 1 < items.len()) else {
            return out;
        };
        let v = idx[i] + 1;
        for slot in idx.iter_mut().skip(i) {
            *slot = v;
        }
    }
}

/// Every `n`-element permutation of `items`, in Ruby's order. Same bounds
/// rules as `combinations_of`.
fn permutations_of(items: &[RubyValue], n: i64) -> Vec<Vec<RubyValue>> {
    if n < 0 || n as usize > items.len() {
        return Vec::new();
    }
    let n = n as usize;
    let mut out = Vec::new();
    let mut chosen: Vec<usize> = Vec::with_capacity(n);
    let mut used = vec![false; items.len()];
    walk_permutations(items, n, &mut chosen, &mut used, &mut out);
    out
}

fn walk_permutations(
    items: &[RubyValue],
    n: usize,
    chosen: &mut Vec<usize>,
    used: &mut Vec<bool>,
    out: &mut Vec<Vec<RubyValue>>,
) {
    if chosen.len() == n {
        out.push(chosen.iter().map(|&i| items[i].clone()).collect());
        return;
    }
    for i in 0..items.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        chosen.push(i);
        walk_permutations(items, n, chosen, used, out);
        chosen.pop();
        used[i] = false;
    }
}

/// `zip`'s `:each` fallback (CRuby `take_items`): a source that isn't
/// `to_ary`-convertible (a Range, an Enumerator) is iterated through its own
/// `each`, collecting up to `n` values -- the collector breaks out at `n`
/// exactly like CRuby's `rb_iter_break`, so an endless source terminates. A
/// source with no `each` at all keeps the respond-to TypeError.
fn take_items_via_each(src: &RubyValue, n: usize) -> Result<Vec<RubyValue>, crate::Signal> {
    let each = crate::symbol::wk::each();
    if !crate::dispatch::responds_to_value(src, each, false) {
        // NOT a `Check_Type` message: `rb_zip`'s own uses `rb_obj_class`,
        // so `nil` reads as `NilClass` here where the expected-Y form reads
        // it as the value. Oracle-verified.
        return Err(type_error!(
            "wrong argument type {} (must respond to :each)",
            crate::builtins::class_name_of(src)
        ));
    }
    let out = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let sink = out.clone();
    let collector = crate::RProc::new(move |a: &[RubyValue]| {
        let mut g = sink.lock();
        // A multi-value yield arrives as one row, like a block's array param.
        g.push(match a {
            [one] => one.clone(),
            many => RubyValue::Array(crate::array_new(many.to_vec())),
        });
        if g.len() >= n {
            return Err(crate::Signal::Break(RubyValue::Nil));
        }
        Ok(RubyValue::Nil)
    });
    match crate::dispatch::send_value(src, each, &[], Some(RubyValue::Proc(collector))) {
        // The break either surfaces here or was absorbed by the iterator's
        // own block-attach site -- both mean "stopped at n", not an error.
        Ok(_) | Err(crate::Signal::Break(_)) => {}
        Err(e) => return Err(e),
    }
    let items = out.lock().clone();
    Ok(items)
}

/// Flattens nested arrays up to `depth` levels (`-1` = fully). Shared by
/// `flatten`, `flatten!` and `Hash#flatten`.
pub(crate) fn flatten_to_depth(
    items: &[RubyValue],
    depth: i64,
) -> Result<Vec<RubyValue>, crate::Signal> {
    flatten_into(items, depth, &mut Vec::new())
}

/// `seen` is the traversal STACK of arrays currently being flattened -- pushed
/// on descent and popped on ascent, so a genuine cycle raises while a merely
/// SHARED sub-array (`[b, b]`) still flattens twice. That is CRuby's rule and
/// its bookkeeping (`rb_ary_flatten`'s ident-hash memo, `rb_hash_delete` on
/// the way back up), and like CRuby the guard runs only at unlimited depth:
/// `a.flatten(1)` stops before re-entry and must not raise.
fn flatten_into(
    items: &[RubyValue],
    depth: i64,
    seen: &mut Vec<usize>,
) -> Result<Vec<RubyValue>, crate::Signal> {
    let mut out = Vec::new();
    for e in items {
        match e {
            RubyValue::Array(inner) if depth != 0 => {
                let guarded = depth < 0;
                let id = std::sync::Arc::as_ptr(inner) as usize;
                if guarded {
                    if seen.contains(&id) {
                        return Err(arg_error!("tried to flatten recursive array"));
                    }
                    seen.push(id);
                }
                let nested = inner.lock().clone();
                out.extend(flatten_into(&nested, depth - 1, seen)?);
                if guarded {
                    seen.pop();
                }
            }
            // Ruby flattens anything that CONVERTS to an Array, not only a
            // real one: `rb_ary_flatten` probes each element with
            // `rb_check_array_type`, so an object answering `to_ary` is
            // descended into. A probe that answers nil (the common case) is
            // just a non-array element.
            other if depth != 0 => match crate::builtins::convert::check_to_ary(other)? {
                Some(RubyValue::Array(inner)) => {
                    let nested = inner.lock().clone();
                    out.extend(flatten_into(&nested, depth - 1, seen)?);
                }
                _ => out.push(other.clone()),
            },
            other => out.push(other.clone()),
        }
    }
    Ok(out)
}

/// `arr[start, len] = value` / `arr[range] = value` -- CRuby's
/// `rb_ary_splice`: replaces the `start..start+len` span with `value`'s
/// `to_ary` coercion (see `splice_elems`), padding with `nil` when `start`
/// lies past the end.
fn array_splice(
    arr: &crate::RArray,
    start: i64,
    len: i64,
    value: &RubyValue,
) -> Result<(), crate::Signal> {
    if len < 0 {
        return Err(index_error!("negative length ({len})"));
    }
    let elems = splice_elems(value)?;
    let mut items = arr.lock();
    let n = items.len() as i64;
    let start = if start < 0 { start + n } else { start };
    if start < 0 {
        return Err(index_error!(
            "index {} too small for array; minimum: {}",
            start - n,
            -n
        ));
    }
    let start = start as usize;
    if start > items.len() {
        items.resize(start, RubyValue::Nil);
    }
    let end = (start + len as usize).min(items.len());
    items.vec().splice(start..end, elems);
    Ok(())
}

/// The splice VALUE's element coercion (CRuby `rb_ary_to_ary`): a plain
/// Array's own elements; a `to_ary`-defining object's coercion (TypeError
/// if it answers a non-Array, non-nil value); anything else as ONE element.
fn splice_elems(value: &RubyValue) -> Result<Vec<RubyValue>, crate::Signal> {
    if let RubyValue::Array(a) = value {
        return Ok(a.lock().to_vec());
    }
    match convert::check_to_ary(value)? {
        Some(RubyValue::Array(a)) => Ok(a.lock().to_vec()),
        _ => Ok(vec![value.clone()]),
    }
}

/// `index_only` -- `dig`'s per-level `[]` (an index through the `to_int`
/// protocol, as CRuby's `rb_ary_at` converts it).
fn index_only(recv: &RubyValue, key: &RubyValue) -> Result<RubyValue, crate::Signal> {
    let RubyValue::Array(a) = recv else {
        unreachable!("Array#dig dispatched on a non-Array receiver");
    };
    Ok(crate::array_get(a, convert::to_index(key)?))
}

/// `sort`/`sort!`'s comparator: the block when given, `rb_cmp` otherwise
/// (incomparable pairs raise real Ruby's ArgumentError).
pub(crate) fn sort_items(
    items: &mut [RubyValue],
    block: &Option<RubyValue>,
) -> Result<(), crate::Signal> {
    let mut failure: Option<crate::Signal> = None;
    if let Some(RubyValue::Proc(p)) = block {
        super::sort::ruby_qsort(items, |a, b| {
            if failure.is_some() {
                return std::cmp::Ordering::Equal;
            }
            match p.call(&[a.clone(), b.clone()]) {
                // The block's answer is validated like a `<=>` result (a
                // Float orders by sign; `nil` fails on the two elements; a
                // non-numeric fails as `comparison of <class> with 0`).
                Ok(r) => match crate::value::cmp_int(&r) {
                    Ok(Some(c)) => c.cmp(&0),
                    Ok(None) => {
                        failure = Some(crate::value::cmp_error(a, b));
                        std::cmp::Ordering::Equal
                    }
                    Err(e) => {
                        failure = Some(e);
                        std::cmp::Ordering::Equal
                    }
                },
                Err(e) => {
                    failure = Some(e);
                    std::cmp::Ordering::Equal
                }
            }
        });
    } else {
        super::sort::ruby_qsort(items, |a, b| {
            if failure.is_some() {
                return std::cmp::Ordering::Equal;
            }
            match crate::value::cmp_or_raise(a, b) {
                Ok(c) => c.cmp(&0),
                Err(e) => {
                    failure = Some(e);
                    std::cmp::Ordering::Equal
                }
            }
        });
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// `select!`/`reject!`/`keep_if`/`delete_if`'s core: keeps elements whose
/// block result matches `keep`; answers self when anything changed, nil
/// otherwise.
fn in_place_filter(
    recv: &RubyValue,
    meth: &str,
    block: Option<RubyValue>,
    keep: bool,
) -> Result<RubyValue, crate::Signal> {
    let RubyValue::Array(handle) = recv else {
        unreachable!("Array table row dispatched on a non-Array receiver");
    };
    let p = block_or_enum!(recv, meth, &[], block);
    check_frozen(handle, recv)?;
    // Elements are compacted as they are judged, live, so a block that raises
    // or breaks leaves the ones it already dropped gone and the rest in place.
    let (mut read, mut write) = (0usize, 0usize);
    let mut judged = Ok(());
    while let Some(e) = { handle.lock().get(read).cloned() } {
        match p.call(std::slice::from_ref(&e)) {
            Ok(v) => {
                read += 1;
                if v.truthy() == keep {
                    if write + 1 != read
                        && let Some(slot) = handle.lock().get_mut(write)
                    {
                        *slot = e;
                    }
                    write += 1;
                }
            }
            Err(sig) => {
                judged = Err(sig);
                break;
            }
        }
    }
    let changed = write < read;
    if changed {
        let mut guard = handle.lock();
        let read = read.min(guard.len());
        if write < read {
            guard.vec().drain(write..read);
        }
    }
    judged?;
    Ok(if changed {
        recv.clone()
    } else {
        RubyValue::Nil
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        (crate::builtins::registered_table(zeo_abi::ARRAY_CLASS)
            .unwrap()
            .instance
            .as_ref()
            .unwrap()
            .lookup)(name)
        .unwrap()
    }

    fn arr(vals: Vec<RubyValue>) -> RubyValue {
        RubyValue::Array(crate::array_new(vals))
    }

    #[test]
    fn push_is_variadic_and_returns_the_receiver() {
        let a = arr(vec![RubyValue::Int(1)]);
        imethod("<<")(&a, &[RubyValue::Int(2), RubyValue::Int(3)], None).unwrap();
        let RubyValue::Array(inner) = &a else {
            panic!()
        };
        assert_eq!(inner.lock().len(), 3);
    }

    fn items_of(v: &RubyValue) -> Vec<String> {
        let RubyValue::Array(inner) = v else {
            panic!("expected an Array")
        };

        inner.lock().iter().map(|e| e.inspect_string()).collect()
    }

    /// `a[start, len] = v` replaces the SPAN with `v`'s elements -- not the
    /// one-index store `a[i] = v`. Oracle-verified shapes; the
    /// `array_splice` example covers them end to end.
    #[test]
    fn index_set_splices_a_start_length_span() {
        let a = arr(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
            RubyValue::Int(3),
            RubyValue::Int(4),
        ]);
        let repl = arr(vec![RubyValue::Int(8), RubyValue::Int(9)]);
        imethod("[]=")(&a, &[RubyValue::Int(1), RubyValue::Int(2), repl], None).unwrap();
        assert_eq!(items_of(&a), ["1", "8", "9", "4"]);
    }

    #[test]
    fn index_set_with_a_zero_length_inserts_without_removing() {
        let a = arr(vec![RubyValue::Int(1), RubyValue::Int(2)]);
        let repl = arr(vec![RubyValue::Int(9)]);
        imethod("[]=")(&a, &[RubyValue::Int(1), RubyValue::Int(0), repl], None).unwrap();
        assert_eq!(items_of(&a), ["1", "9", "2"]);
    }

    #[test]
    fn index_set_splice_shrinks_when_the_replacement_is_shorter() {
        let a = arr(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
            RubyValue::Int(3),
        ]);
        let repl = arr(vec![RubyValue::Int(9)]);
        imethod("[]=")(&a, &[RubyValue::Int(0), RubyValue::Int(3), repl], None).unwrap();
        assert_eq!(items_of(&a), ["9"]);
    }

    /// A non-Array value inserts as ONE element (no to_ary here).
    #[test]
    fn index_set_splice_inserts_a_scalar_as_one_element() {
        let a = arr(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
            RubyValue::Int(3),
        ]);
        imethod("[]=")(
            &a,
            &[RubyValue::Int(0), RubyValue::Int(2), RubyValue::Int(9)],
            None,
        )
        .unwrap();
        assert_eq!(items_of(&a), ["9", "3"]);
    }

    #[test]
    fn index_set_splice_past_the_end_nil_pads_first() {
        let a = arr(vec![RubyValue::Int(1)]);
        let repl = arr(vec![RubyValue::Int(9)]);
        imethod("[]=")(&a, &[RubyValue::Int(3), RubyValue::Int(0), repl], None).unwrap();
        assert_eq!(items_of(&a), ["1", "nil", "nil", "9"]);
    }

    /// The expression VALUE is the right-hand side as written -- never the
    /// coercion, never the receiver.
    #[test]
    fn index_set_splice_answers_the_value_as_written() {
        let a = arr(vec![RubyValue::Int(1), RubyValue::Int(2)]);
        let repl = arr(vec![RubyValue::Int(9)]);
        let out = imethod("[]=")(&a, &[RubyValue::Int(0), RubyValue::Int(1), repl], None).unwrap();
        assert_eq!(out.inspect_string(), "[9]");
    }

    #[test]
    fn index_set_splices_an_inclusive_range() {
        let a = arr(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
            RubyValue::Int(3),
            RubyValue::Int(4),
        ]);
        let range = crate::builtins::range::range_value(
            Some(RubyValue::Int(1)),
            Some(RubyValue::Int(2)),
            false,
        );
        imethod("[]=")(&a, &[range, RubyValue::Int(9)], None).unwrap();
        assert_eq!(items_of(&a), ["1", "9", "4"]);
    }

    #[test]
    fn index_set_splices_an_exclusive_range() {
        let a = arr(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
            RubyValue::Int(3),
            RubyValue::Int(4),
        ]);
        let range = crate::builtins::range::range_value(
            Some(RubyValue::Int(1)),
            Some(RubyValue::Int(3)),
            true,
        );
        imethod("[]=")(&a, &[range, RubyValue::Int(9)], None).unwrap();
        assert_eq!(items_of(&a), ["1", "9", "4"]);
    }

    /// An endless range splices to the end; a beginless one from the start.
    #[test]
    fn index_set_splices_open_ended_ranges() {
        let a = arr(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
            RubyValue::Int(3),
        ]);
        let endless = crate::builtins::range::range_value(Some(RubyValue::Int(1)), None, false);
        imethod("[]=")(&a, &[endless, RubyValue::Int(9)], None).unwrap();
        assert_eq!(items_of(&a), ["1", "9"]);

        let b = arr(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
            RubyValue::Int(3),
        ]);
        let beginless = crate::builtins::range::range_value(None, Some(RubyValue::Int(1)), false);
        imethod("[]=")(&b, &[beginless, RubyValue::Int(9)], None).unwrap();
        assert_eq!(items_of(&b), ["9", "3"]);
    }

    /// The plain one-index store still stores (no splice).
    #[test]
    fn index_set_with_two_args_and_an_int_index_stores_one_element() {
        let a = arr(vec![RubyValue::Int(1), RubyValue::Int(2)]);
        imethod("[]=")(&a, &[RubyValue::Int(0), RubyValue::Int(9)], None).unwrap();
        assert_eq!(items_of(&a), ["9", "2"]);
    }

    #[test]
    fn to_h_maps_each_element_through_a_block() {
        let a = arr(vec![RubyValue::Array(crate::array_new(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
        ]))]);
        // `{ |pair| [pair[1], pair[0]] }` -- an Array yields ONE value per
        // element, so the block sees the element itself.
        let p: crate::RProc = crate::RProc::new(|args: &[RubyValue]| {
            let RubyValue::Array(pair) = &args[0] else {
                panic!("expected the element")
            };
            let pair = pair.lock().clone();
            Ok(RubyValue::Array(crate::array_new(vec![
                pair[1].clone(),
                pair[0].clone(),
            ])))
        });
        let out = imethod("to_h")(&a, &[], Some(RubyValue::Proc(p))).unwrap();
        assert_eq!(out.inspect_string(), "{2 => 1}");
    }

    #[test]
    fn to_h_without_a_block_requires_pair_shaped_elements() {
        let a = arr(vec![RubyValue::Array(crate::array_new(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
        ]))]);
        let out = imethod("to_h")(&a, &[], None).unwrap();
        assert_eq!(out.inspect_string(), "{1 => 2}");
    }

    #[test]
    fn index_rejects_a_symbol_with_a_type_error_shape() {
        let a = arr(vec![RubyValue::Int(1)]);
        let sym = RubyValue::Symbol(crate::Symbol::intern("x"));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            imethod("[]")(&a, &[sym], None)
        }));
        assert!(r.is_err()); // registry-less: TypeError surfaces as a panic
    }

    #[test]
    fn each_yields_every_element_and_returns_the_receiver() {
        let a = arr(vec![RubyValue::Int(1), RubyValue::Int(2)]);
        let seen = std::sync::Arc::new(parking_lot::Mutex::new(0i64));
        let seen2 = std::sync::Arc::clone(&seen);
        let p: crate::RProc = crate::RProc::new(move |args: &[RubyValue]| {
            if let RubyValue::Int(i) = &args[0] {
                *seen2.lock() += i;
            }
            Ok(RubyValue::Nil)
        });
        imethod("each")(&a, &[], Some(RubyValue::Proc(p))).unwrap();
        assert_eq!(*seen.lock(), 3);
    }
}

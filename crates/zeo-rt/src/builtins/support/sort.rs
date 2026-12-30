//! The two orderings CRuby sorts with, ported so a tie lands where ruby's
//! does.
//!
//! Ruby documents `sort`'s order for equal elements as indeterminate, but a
//! golden records the answer all the same, and a comparator that prints shows
//! which pairs were asked about, so "indeterminate" is not a thing zeo can
//! choose for itself. CRuby reaches that answer two ways and zeo has to reach
//! it the same two ways:
//!
//! * `merge_sort` -- `rb_ary_merge_sort`, the same on every platform.
//! * `rb_uniform_intro_sort_2` -- the introsort `sort_by` uses in its place
//!   when every key is a fixnum or a Float. It is a different permutation
//!   entirely, so `uniform_bits` below decides which of the two runs, exactly
//!   as `sort_by_i` does.

use crate::RubyValue;
use crate::Signal;
use std::cmp::Ordering;

/// A range up to this long is sorted by insertion (`ARY_SORT_INSERTION_MAX`).
const INSERTION_MAX: usize = 4;

/// `rb_ary_merge_sort`: a stable top-down mergesort, making the comparisons
/// CRuby makes in the order CRuby makes them. The first failure ends the sort
/// and leaves `items` a permutation of what it was.
pub(crate) fn merge_sort<T, E>(
    items: &mut [T],
    mut cmp: impl FnMut(&T, &T) -> Result<Ordering, E>,
) -> Result<(), E> {
    let mut buf = match items.len() > INSERTION_MAX {
        // The left half and what is merged ahead of it never exceed the whole.
        true => Vec::with_capacity(items.len()),
        false => Vec::new(),
    };
    merge_range(items, buf.spare_capacity_mut(), &mut cmp)
}

fn merge_range<T, E>(
    items: &mut [T],
    buf: &mut [std::mem::MaybeUninit<T>],
    cmp: &mut impl FnMut(&T, &T) -> Result<Ordering, E>,
) -> Result<(), E> {
    let n = items.len();
    if n <= INSERTION_MAX {
        for i in 1..n {
            let mut j = i;
            while j > 0 && cmp(&items[j - 1], &items[j])?.is_gt() {
                items.swap(j - 1, j);
                j -= 1;
            }
        }
        return Ok(());
    }
    let mid = n / 2;
    merge_range(&mut items[..mid], buf, cmp)?;
    merge_range(&mut items[mid..], buf, cmp)?;
    if cmp(&items[mid - 1], &items[mid])?.is_le() {
        return Ok(());
    }
    let mut m = Merge {
        items,
        buf,
        left: 0,
        mid,
        right: mid,
    };
    while m.left < mid && m.right < n {
        let take_left = cmp(&m.items[m.left], &m.items[m.right])?.is_le();
        m.take(take_left);
    }
    Ok(())
}

/// A merge under way. `items[..left]` and `items[mid..right]` have moved to
/// the front of `buf`, and dropping this moves everything back, so a failing
/// comparison (or a panicking one) leaves every element in place exactly once.
struct Merge<'a, T> {
    items: &'a mut [T],
    buf: &'a mut [std::mem::MaybeUninit<T>],
    left: usize,
    mid: usize,
    right: usize,
}

impl<T> Merge<'_, T> {
    fn merged(&self) -> usize {
        self.left + (self.right - self.mid)
    }

    fn take(&mut self, from_left: bool) {
        let out = self.merged();
        let side = if from_left { &mut self.left } else { &mut self.right };
        // SAFETY: the element at `side` has not moved yet, and stepping past
        // it is what records that it now lives in `buf`.
        self.buf[out].write(unsafe { std::ptr::read(&self.items[*side]) });
        *side += 1;
    }
}

impl<T> Drop for Merge<'_, T> {
    fn drop(&mut self) {
        let (merged, rest) = (self.merged(), self.mid - self.left);
        let base = self.items.as_mut_ptr();
        // SAFETY: `items[left..mid]` is what is left of the left side, and the
        // slots up to `right` are the `merged + rest` ones this fills. The
        // first `merged` of `buf` are initialized and move out of it here.
        unsafe {
            std::ptr::copy(base.add(self.left), base.add(self.right - rest), rest);
            std::ptr::copy_nonoverlapping(self.buf.as_ptr().cast(), base, merged);
        }
    }
}

/// A `sort_by` key/element pair, laid out as CRuby's `rb_uniform_sort_data`.
type Decorated = (RubyValue, RubyValue);

/// `rb_nmin_run`: what `min(n)`, `max(n)`, `min_by(n)` and `max_by(n)` answer.
///
/// NOT "sort everything and take n". CRuby buffers `4n` elements, then
/// QUICKSELECTS them down to `n` and remembers the last pivot as a LIMIT --
/// after which an element no better than the limit is dropped without being
/// buffered at all. So the SET of survivors among equal keys, not just their
/// order, is decided by where quickselect's partition happened to land, and
/// only the survivors are sorted at the end.
pub(crate) struct Nmin<F> {
    n: usize,
    /// `max`/`max_by`: the comparison is read backwards.
    rev: bool,
    /// `(key, element)`. Without a `_by` block the key IS the element, which
    /// is what makes one buffer serve both -- CRuby's `GETPTR` points at the
    /// key slot either way.
    buf: Vec<Decorated>,
    limit: Option<RubyValue>,
    cmp: F,
}

impl<F: FnMut(&RubyValue, &RubyValue) -> Result<i32, Signal>> Nmin<F> {
    pub(crate) fn new(n: usize, rev: bool, cmp: F) -> Self {
        Nmin {
            n,
            rev,
            buf: Vec::with_capacity(n.saturating_mul(4)),
            limit: None,
            cmp,
        }
    }

    /// One element, with its key. Answers once the buffer has been filtered,
    /// which is where the limit is set.
    pub(crate) fn push(&mut self, key: RubyValue, elem: RubyValue) -> Result<(), Signal> {
        if self.n == 0 {
            return Ok(());
        }
        if let Some(limit) = self.limit.clone() {
            let c = self.ordered(&key, &limit)?;
            if c >= 0 {
                return Ok(());
            }
        }
        self.buf.push((key, elem));
        if self.buf.len() == self.n * 4 {
            self.filter()?;
        }
        Ok(())
    }

    /// The survivors, in CRuby's order: sorted, then reversed for `max`.
    pub(crate) fn finish(mut self) -> Result<Vec<RubyValue>, Signal> {
        self.filter()?;
        let (cmp, rev) = (&mut self.cmp, self.rev);
        merge_sort(&mut self.buf, |a, b| cmp(&a.0, &b.0).map(|c| c.cmp(&0)))?;
        let mut out: Vec<RubyValue> = self.buf.into_iter().map(|(_, e)| e).collect();
        if rev {
            out.reverse();
        }
        Ok(out)
    }

    fn ordered(&mut self, a: &RubyValue, b: &RubyValue) -> Result<i32, Signal> {
        let c = (self.cmp)(a, b)?;
        Ok(if self.rev { -c } else { c })
    }

    /// `nmin_filter`: quickselect the buffer down to `n`, pivot at the
    /// midpoint, with equal elements gathered at the right and moved back to
    /// the middle. The LAST PIVOT becomes the limit.
    fn filter(&mut self) -> Result<(), Signal> {
        if self.buf.len() <= self.n {
            return Ok(());
        }
        let (mut left, mut right) = (0isize, self.buf.len() as isize - 1);
        let n = self.n as isize;
        let store_index = loop {
            let mut pivot = left + (right - left) / 2;
            let mut num_pivots = 1isize;
            self.buf.swap(pivot as usize, right as usize);
            pivot = right;

            let mut store_index = left;
            let mut i = left;
            while i <= right - num_pivots {
                let c = {
                    let (a, b) = (
                        self.buf[i as usize].0.clone(),
                        self.buf[pivot as usize].0.clone(),
                    );
                    self.ordered(&a, &b)?
                };
                if c == 0 {
                    self.buf.swap(i as usize, (right - num_pivots) as usize);
                    num_pivots += 1;
                    continue;
                }
                if c < 0 {
                    self.buf.swap(i as usize, store_index as usize);
                    store_index += 1;
                }
                i += 1;
            }
            // The equal run sits at the far right; walk it back so it lands
            // just past the elements that sorted before the pivot.
            let mut j = store_index;
            let mut i = right;
            while right - num_pivots < i {
                if i <= j {
                    break;
                }
                self.buf.swap(j as usize, i as usize);
                j += 1;
                i -= 1;
            }
            if store_index <= n && n <= store_index + num_pivots {
                break store_index;
            }
            if n < store_index {
                right = store_index - 1;
            } else {
                left = store_index + num_pivots;
            }
        };
        self.limit = Some(self.buf[store_index as usize].0.clone());
        self.buf.truncate(self.n);
        Ok(())
    }
}

/// CRuby's `SORT_BY_UNIFORMED` bits for one key: `num` (fixnum or Float),
/// `flo`, `fix`. `sort_by_i` ANDs these across every key, and the uniform
/// sort runs when anything survives.
pub(crate) fn uniform_bits(v: &RubyValue) -> u8 {
    // CRuby's FIXNUM is 63-bit, so an `Int` past that is a Bignum to ruby and
    // takes the mergesort with everything else that is not a raw number.
    let fix = matches!(v, RubyValue::Int(i) if (-(1 << 62)..1 << 62).contains(i));
    let flo = matches!(v, RubyValue::Float(_));
    (u8::from(fix || flo) << 2) | (u8::from(flo) << 1) | u8::from(fix)
}

/// The comparison state the sort carries: CRuby raises out of the middle of
/// the sort when a NaN turns up, so zeo keeps the first failure and hands the
/// half-sorted array back to be discarded.
struct Uniform {
    failure: Option<Signal>,
}

impl Uniform {
    /// `rb_uniform_is_less`. The operand order below is the one CRuby hands
    /// `rb_float_cmp`, so a NaN's message names the same two values.
    fn less(&mut self, a: &RubyValue, b: &RubyValue) -> bool {
        match (a, b) {
            (RubyValue::Int(x), RubyValue::Int(y)) => x < y,
            (RubyValue::Int(_), _) => self.cmp(b, a).is_some_and(|c| c > 0),
            _ => self.cmp(a, b).is_some_and(|c| c < 0),
        }
    }

    /// `rb_uniform_is_larger`.
    fn larger(&mut self, a: &RubyValue, b: &RubyValue) -> bool {
        match (a, b) {
            (RubyValue::Int(x), RubyValue::Int(y)) => x > y,
            (RubyValue::Int(_), _) => self.cmp(b, a).is_some_and(|c| c < 0),
            _ => self.cmp(a, b).is_some_and(|c| c > 0),
        }
    }

    fn cmp(&mut self, a: &RubyValue, b: &RubyValue) -> Option<i64> {
        if self.failure.is_some() {
            return None;
        }
        match a.rb_cmp(b) {
            Some(c) => Some(c),
            None => {
                self.failure = Some(crate::value::cmp_error(a, b));
                None
            }
        }
    }
}

/// `rb_uniform_intro_sort_2`. Answers the comparison error CRuby would have
/// raised from inside the sort; the half-sorted array goes with it.
pub(crate) fn uniform_intro_sort(items: &mut [Decorated]) -> Result<(), Signal> {
    let mut u = Uniform { failure: None };
    let n = items.len();
    if n < 2 {
        return Ok(());
    }
    // Already non-decreasing -- CRuby leaves the array alone, which makes the
    // uniform path stable for input that is already in order.
    let mut sorted = true;
    for i in 1..n {
        if u.larger(&items[i - 1].0, &items[i].0) {
            sorted = false;
            break;
        }
    }
    if let Some(e) = u.failure {
        return Err(e);
    }
    if sorted {
        return Ok(());
    }
    let d = (usize::BITS - 1 - n.leading_zeros()) as usize;
    quicksort_intro(items, d << 1, &mut u);
    match u.failure {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// `med3_val`.
fn med3(a: &RubyValue, b: &RubyValue, c: &RubyValue, u: &mut Uniform) -> RubyValue {
    let pick = if u.less(a, b) {
        if u.less(b, c) {
            b
        } else if u.less(c, a) {
            a
        } else {
            c
        }
    } else if u.less(c, b) {
        b
    } else if u.less(a, c) {
        a
    } else {
        c
    };
    pick.clone()
}

/// `rb_uniform_insertionsort_2`. CRuby shifts a hole down the array; the
/// rotate below moves the same element to the same place after the same
/// comparisons.
fn insertion_sort(items: &mut [Decorated], u: &mut Uniform) {
    for index in 1..items.len() {
        let pos = if u.less(&items[index].0, &items[0].0) {
            0
        } else {
            let mut k = index;
            loop {
                k -= 1;
                if !u.less(&items[index].0, &items[k].0) {
                    break k + 1;
                }
            }
        };
        items[pos..=index].rotate_right(1);
    }
}

/// `rb_uniform_heap_down_2`, over a heap whose live region is `..=len`.
fn heap_down(items: &mut [Decorated], mut offset: usize, len: usize, u: &mut Uniform) {
    let tmp = items[offset].clone();
    loop {
        let mut c = (offset << 1) + 1;
        if c > len {
            break;
        }
        if c < len && u.less(&items[c].0, &items[c + 1].0) {
            c += 1;
        }
        if !u.less(&tmp.0, &items[c].0) {
            break;
        }
        items[offset] = items[c].clone();
        offset = c;
    }
    items[offset] = tmp;
}

/// `rb_uniform_heapsort_2`.
fn heapsort(items: &mut [Decorated], u: &mut Uniform) {
    let n = items.len();
    if n < 2 {
        return;
    }
    let mut offset = n >> 1;
    while offset > 0 {
        offset -= 1;
        heap_down(items, offset, n - 1, u);
    }
    let mut offset = n - 1;
    while offset > 0 {
        items.swap(0, offset);
        offset -= 1;
        heap_down(items, 0, offset, u);
    }
}

/// `rb_uniform_quicksort_intro_2`.
fn quicksort_intro(items: &mut [Decorated], d: usize, u: &mut Uniform) {
    let n = items.len();
    if n <= 16 {
        insertion_sort(items, u);
        return;
    }
    if d == 0 {
        heapsort(items, u);
        return;
    }
    let x = med3(&items[0].0, &items[n >> 1].0, &items[n - 1].0, u);
    // `j` walks off the front when the pivot is the first element, exactly as
    // CRuby's pointer does, so the cursors are signed.
    // The pivot is one of the three sampled elements, so each scan meets it
    // and stops; the bounds are belt and braces against a comparator that is
    // not a strict weak ordering, where CRuby would read off the array.
    let (mut i, mut j) = (0isize, n as isize - 1);
    loop {
        while i < n as isize && u.less(&items[i as usize].0, &x) {
            i += 1;
        }
        while j >= 0 && u.less(&x, &items[j as usize].0) {
            j -= 1;
        }
        if i > j {
            break;
        }
        items.swap(i as usize, j as usize);
        i += 1;
        j -= 1;
        if i > j {
            break;
        }
    }
    let (i, j) = (i as usize, (j + 1) as usize);
    if n - j > 1 {
        quicksort_intro(&mut items[j..], d - 1, u);
    }
    if i > 1 {
        quicksort_intro(&mut items[..i], d - 1, u);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pairs `merge_sort` asks about, as `a:b`.
    fn trace(items: &[i32]) -> (Vec<i32>, String) {
        let mut asked = Vec::new();
        let mut sorted = items.to_vec();
        merge_sort(&mut sorted, |a, b| {
            asked.push(format!("{a}:{b}"));
            Ok::<_, ()>(a.cmp(b))
        })
        .unwrap();
        (sorted, asked.join(" "))
    }

    /// Recorded from ruby 4.1.0 with a `<=>` that prints its operands.
    #[test]
    fn the_comparisons_are_rubys() {
        assert_eq!(trace(&[2, 3, 1]).1, "2:3 3:1 2:1");
        assert_eq!(trace(&[2, 1, 4, 3]).1, "2:1 2:4 4:3 2:3");
        assert_eq!(trace(&[5, 1, 4, 2, 3]).1, "5:1 4:2 4:3 2:3 5:2 1:2 5:2 5:3 5:4");
        let (sorted, asked) = trace(&[3, 1, 4, 1, 5, 9, 2, 6]);
        assert_eq!(sorted, [1, 1, 2, 3, 4, 5, 6, 9]);
        assert_eq!(asked, "3:1 3:4 4:1 3:1 1:1 5:9 9:2 5:2 9:6 5:6 4:2 1:2 1:2 3:2 3:5 4:5");
    }

    #[test]
    fn a_failing_comparison_loses_no_element() {
        let whole: Vec<String> = (0..40).map(|i| format!("{:02}", i * 7 % 40)).collect();
        for stop in 0..160 {
            let mut items = whole.clone();
            let mut left: i32 = stop;
            let r = merge_sort(&mut items, |a, b| {
                left -= 1;
                if left < 0 { Err(()) } else { Ok(a.cmp(b)) }
            });
            if r.is_ok() {
                assert!(items.is_sorted());
            }
            items.sort();
            assert!(items.iter().enumerate().all(|(i, s)| *s == format!("{i:02}")));
        }
    }
}

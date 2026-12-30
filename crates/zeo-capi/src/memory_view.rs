//! `ruby/memory_view.h`: one object lending its memory to another.
//!
//! A class registers three C functions, and whoever wants the memory of one
//! of its instances asks `rb_memory_view_get` for a filled-in
//! [`MemoryView`]. The layout language (`"ccc2f3x2d4q!<"`) is a cousin of
//! `Array#pack`'s and is read here, as Ruby 4.1.0's `memory_view.c` reads it.
//!
//! Upstream keeps a class's entry in a hidden instance variable. Here it is
//! a table by class, because nothing in Ruby can see either. Upstream also
//! publishes the table of exported objects as
//! `rb_memory_view_exported_object_registry`, for its own test to count;
//! here an exported object is a pinned handle and that variable stays unset.

use super::convert::{to_value, value_of};
use super::object::send;
use super::value::{self, Value};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::{Mutex, PoisonError};
use zeo_rt::dispatch::ClassId;
use zeo_rt::{RubyValue, Signal};

/// `rb_memory_view_item_component_t`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Component {
    format: c_char,
    native_size_p: bool,
    little_endian_p: bool,
    offset: usize,
    size: usize,
    repeat: usize,
}

/// `rb_memory_view_t`.
#[repr(C)]
pub struct MemoryView {
    obj: Value,
    data: *mut c_void,
    byte_size: isize,
    readonly: bool,
    format: *const c_char,
    item_size: isize,
    components: *mut Component,
    components_len: usize,
    ndim: isize,
    shape: *const isize,
    strides: *const isize,
    sub_offsets: *const isize,
    private_data: *mut c_void,
    entry: *const Entry,
}

/// `rb_memory_view_entry_t`.
#[repr(C)]
pub struct Entry {
    get: unsafe extern "C-unwind" fn(Value, *mut MemoryView, c_int) -> bool,
    release: Option<unsafe extern "C-unwind" fn(Value, *mut MemoryView) -> bool>,
    available: unsafe extern "C-unwind" fn(Value) -> bool,
}

/// An entry's address. It is a static in the extension's image, which is
/// never unloaded.
static ENTRIES: Mutex<Option<HashMap<ClassId, usize>>> = Mutex::new(None);

fn with_entries<R>(f: impl FnOnce(&mut HashMap<ClassId, usize>) -> R) -> R {
    let mut entries = ENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
    f(entries.get_or_insert_default())
}

/// The entry of `v`'s class or of its nearest superclass below `Object`.
///
/// # Safety
///
/// `v` is an extension's own `VALUE`.
unsafe fn entry_for(v: Value) -> Result<Option<&'static Entry>, Signal> {
    // SAFETY: the caller's contract.
    let mut class = unsafe { value_of(v) }.class_id();
    loop {
        if let Some(at) = with_entries(|entries| entries.get(&class).copied()) {
            // SAFETY: `rb_memory_view_register` stored the address of a
            // static `rb_memory_view_entry_t`.
            return Ok(Some(unsafe { &*(at as *const Entry) }));
        }
        match send(&RubyValue::Class(class), "superclass", &[])? {
            RubyValue::Class(up) if up != zeo_abi::OBJECT_CLASS => class = up,
            _ => return Ok(None),
        }
    }
}

/// One item of a format: `4q!<`, less the padding before it.
struct Item {
    native: bool,
    big: bool,
    size: usize,
    align: usize,
    count: usize,
    /// How many bytes of the format spelled it.
    len: usize,
}

/// Read the item at the start of `format`; `None` is a spelling `pack`'s
/// language does not have.
fn read_item(format: &[u8]) -> Option<Item> {
    let kind = *format.first()?;
    let (mut native, mut endian) = (false, None);
    let mut len = 1;
    while let Some(&c) = format.get(len) {
        match c {
            b'!' | b'_' if b"sSiIlLqQjJ".contains(&kind) => native = true,
            b'<' | b'>' if b"sSiIlLqQjJ".contains(&kind) && endian.is_none() => endian = Some(c),
            b'!' | b'_' | b'<' | b'>' => return None,
            _ => break,
        }
        len += 1;
    }
    let digits = format[len..].iter().take_while(|c| c.is_ascii_digit());
    let mut count = None;
    for digit in digits {
        let so_far: usize = count.unwrap_or(0);
        count = Some(
            so_far
                .checked_mul(10)?
                .checked_add(usize::from(digit - b'0'))?,
        );
        len += 1;
    }
    let size = match kind {
        b'x' | b'c' | b'C' => 1,
        b's' | b'S' | b'n' | b'v' => 2,
        b'l' | b'L' if native => size_of::<std::ffi::c_long>(),
        b'i' | b'I' | b'l' | b'L' | b'N' | b'V' | b'f' | b'e' | b'g' => 4,
        b'q' | b'Q' | b'd' | b'E' | b'G' | b'j' | b'J' => 8,
        _ => return None,
    };
    let big = match kind {
        b'g' | b'G' | b'n' | b'N' => true,
        b'e' | b'E' | b'v' | b'V' => false,
        _ => endian.map_or(cfg!(target_endian = "big"), |c| c == b'>'),
    };
    Some(Item {
        native,
        big,
        size,
        // Every one of these is aligned to its size on the 64-bit targets.
        align: size,
        count: count.unwrap_or(1),
        len,
    })
}

/// The size of one element of `format` and its members, or the offset in
/// `format` of the first item that is wrong.
fn parse_format(format: &[u8]) -> Result<(usize, Vec<Component>), usize> {
    let aligned = format.first() == Some(&b'|');
    let mut at = usize::from(aligned);
    let (mut total, mut widest) = (0usize, 1);
    let mut members = Vec::new();
    while let Some(&kind) = format.get(at) {
        if kind == b' ' || (b'\t'..=b'\r').contains(&kind) {
            at += 1;
            continue;
        }
        let item = read_item(&format[at..]).ok_or(at)?;
        if aligned {
            total = total.next_multiple_of(item.align);
            widest = widest.max(item.align);
        }
        if kind != b'x' {
            members.push(Component {
                format: kind as c_char,
                native_size_p: item.native,
                little_endian_p: !item.big,
                offset: total,
                size: item.size,
                repeat: item.count,
            });
        }
        let bytes = item.size.checked_mul(item.count).ok_or(at)?;
        total = total
            .checked_add(bytes)
            .filter(|total| isize::try_from(*total).is_ok_and(|n| n < isize::MAX - 8))
            .ok_or(at)?;
        at += item.len;
    }
    Ok((total.next_multiple_of(widest), members))
}

/// `rb_memory_view_parse_item_format`'s body, for its two callers here.
///
/// # Safety
///
/// `format` is NULL or a C string, and each other pointer is NULL or
/// writable.
unsafe fn parse_into(
    format: *const c_char,
    members: *mut *mut Component,
    n_members: *mut usize,
    err: *mut *const c_char,
) -> isize {
    if format.is_null() {
        return 1;
    }
    // SAFETY: the caller's contract.
    let bytes = unsafe { CStr::from_ptr(format) }.to_bytes();
    let (total, parsed) = match parse_format(bytes) {
        Ok(parsed) => parsed,
        Err(at) => {
            if !err.is_null() {
                // SAFETY: `err` is writable and `at` is inside the format.
                unsafe { *err = format.add(at) };
            }
            return -1;
        }
    };
    if !members.is_null() && !n_members.is_null() {
        // SAFETY: the block holds `parsed.len()` components, and C frees it
        // with `xfree`.
        unsafe {
            let block = super::alloc::xcalloc(parsed.len().max(1), size_of::<Component>());
            let block = block.cast::<Component>();
            std::ptr::copy_nonoverlapping(parsed.as_ptr(), block, parsed.len());
            *members = block;
            *n_members = parsed.len();
        }
    }
    total as isize
}

/// Repetition `i` of `member`, as Ruby spells the number.
///
/// # Safety
///
/// `item` points at an element that holds `member`.
unsafe fn read_member(item: *const u8, member: &Component, i: usize) -> Result<Value, Signal> {
    // SAFETY: the caller's contract.
    let at = unsafe { item.add(member.offset + i * member.size) };
    let mut raw = [0u8; 8];
    let size = member.size.min(8);
    // SAFETY: as above; a component's size is at most eight.
    unsafe { std::ptr::copy_nonoverlapping(at, raw.as_mut_ptr(), size) };
    if !member.little_endian_p {
        raw[..size].reverse();
    }
    let bits = u64::from_le_bytes(raw);
    let unused = 64 - 8 * size as u32;
    let signed = ((bits << unused) as i64) >> unused;
    let n = match member.format as u8 {
        b'f' | b'e' | b'g' => RubyValue::Float(f64::from(f32::from_bits(bits as u32))),
        b'd' | b'E' | b'G' => RubyValue::Float(f64::from_bits(bits)),
        b'c' | b's' | b'i' | b'l' | b'q' | b'j' => RubyValue::Int(signed),
        _ => match i64::try_from(bits) {
            Ok(n) => RubyValue::Int(n),
            Err(_) => zeo_rt::builtins::integer::int_value(num_bigint::BigInt::from(bits)),
        },
    };
    to_value(&n)
}

/// # Safety
///
/// `item` is NULL or points at an element holding all `n` of `members`,
/// which is NULL or an array of `n` components.
unsafe fn read_members(
    item: *const c_void,
    members: *const Component,
    n: usize,
) -> Result<Value, Signal> {
    if item.is_null() || members.is_null() || n == 0 {
        return Ok(value::Q_NIL);
    }
    let item = item.cast::<u8>();
    // SAFETY: the caller's contract.
    let members = unsafe { std::slice::from_raw_parts(members, n) };
    if let [only] = members
        && only.repeat == 1
    {
        // SAFETY: as above.
        return unsafe { read_member(item, only, 0) };
    }
    let mut all = Vec::new();
    for member in members {
        for i in 0..member.repeat {
            // SAFETY: as above.
            all.push(unsafe { value_of(read_member(item, member, i)?) });
        }
    }
    to_value(&RubyValue::Array(zeo_rt::array_new(all)))
}

/// A view's per-dimension numbers, or `None` for NULL.
///
/// # Safety
///
/// `at` is NULL or an array of `ndim` numbers that outlives the borrow.
unsafe fn dims<'a>(at: *const isize, ndim: isize) -> Option<&'a [isize]> {
    let n = usize::try_from(ndim).unwrap_or(0);
    // SAFETY: the caller's contract.
    (!at.is_null()).then(|| unsafe { std::slice::from_raw_parts(at, n) })
}

/// Whether strides that start at `item_size` and grow by each dimension of
/// `shape`, innermost first, are the view's.
fn contiguous<'a>(
    item_size: isize,
    shape_and_strides: impl Iterator<Item = (&'a isize, &'a isize)>,
) -> bool {
    let mut expected = item_size;
    for (extent, stride) in shape_and_strides {
        if *stride != expected {
            return false;
        }
        expected = expected.wrapping_mul(*extent);
    }
    true
}

/// # Safety
///
/// `view` is filled in, and `indices` has one number per dimension.
unsafe fn item_pointer(view: &MemoryView, indices: *const isize) -> *mut c_void {
    // SAFETY: the caller's contract.
    let (indices, shape, strides, sub_offsets) = unsafe {
        (
            dims(indices, view.ndim).unwrap_or_default(),
            dims(view.shape, view.ndim),
            dims(view.strides, view.ndim),
            dims(view.sub_offsets, view.ndim),
        )
    };
    let mut at = view.data.cast::<u8>();
    match strides {
        Some(strides) => {
            for (i, (index, stride)) in indices.iter().zip(strides).enumerate() {
                at = at.wrapping_offset(index * stride);
                if view.ndim > 1
                    && let Some(&within) = sub_offsets.and_then(|offsets| offsets.get(i))
                    && within >= 0
                {
                    // SAFETY: a dimension with a suboffset is an array of
                    // pointers.
                    at = unsafe { at.cast::<*mut u8>().read() }.wrapping_offset(within);
                }
            }
        }
        // Row by row, with nothing between the items.
        None => {
            let mut stride = view.item_size;
            for (i, index) in indices.iter().enumerate().rev() {
                at = at.wrapping_offset(index * stride);
                stride *= shape.map_or(1, |shape| shape[i]);
            }
        }
    }
    at.cast()
}

/// # Safety
///
/// `view` is filled in.
unsafe fn describe_items(view: &mut MemoryView) -> Result<(), Signal> {
    if !view.components.is_null() {
        return Ok(());
    }
    let mut err = std::ptr::null();
    let (members, count) = (&raw mut view.components, &raw mut view.components_len);
    // SAFETY: a view's format is NULL or a C string.
    if unsafe { parse_into(view.format, members, count, &raw mut err) } >= 0 {
        return Ok(());
    }
    // SAFETY: a wrong format is not NULL, and `err` is inside it.
    let format = unsafe { CStr::from_ptr(view.format) }.to_string_lossy();
    let at = err as usize - view.format as usize;
    Err(zeo_rt::builtins::runtime_error!(
        "Unable to parse item format at {at} in \"{format}\""
    ))
}

crate::cext_fn! {
    fn rb_memory_view_register(class: Value, entry: *const Entry) -> bool {
        // SAFETY: an extension's own `VALUE`.
        let class = match unsafe { value_of(class) } {
            RubyValue::Class(class) => class,
            other => return Err(zeo_rt::builtins::wrong_arg_type(&other, "Class")),
        };
        let added = with_entries(|entries| {
            let slot = entries.entry(class);
            let new = matches!(slot, std::collections::hash_map::Entry::Vacant(_));
            slot.or_insert(entry as usize);
            new
        });
        if !added && matches!(zeo_rt::globals::global_get(0, "$VERBOSE"), RubyValue::Bool(true)) {
            let name = zeo_rt::dispatch::class_name(class).unwrap_or_default();
            zeo_rt::builtins::warning::rb_warn(
                &format!("Duplicated registration of memory view to {name}"),
            );
        }
        Ok(added)
    }

    fn rb_memory_view_available_p(obj: Value) -> bool {
        // SAFETY: an extension's own `VALUE`, handed back to its own function.
        unsafe { Ok(entry_for(obj)?.is_some_and(|entry| (entry.available)(obj))) }
    }

    fn rb_memory_view_get(obj: Value, view: *mut MemoryView, flags: c_int) -> bool {
        // SAFETY: as above; `view` is the caller's to fill.
        unsafe {
            let Some(entry) = entry_for(obj)? else {
                return Ok(false);
            };
            if !(entry.available)(obj) || !(entry.get)(obj, view, flags) {
                return Ok(false);
            }
            (*view).entry = entry;
            // The view outlives this call, and so must its object.
            if !value::is_special_const((*view).obj) {
                super::handles::pin_raw((*view).obj);
            }
        }
        Ok(true)
    }

    fn rb_memory_view_release(view: *mut MemoryView) -> bool {
        // SAFETY: a view `rb_memory_view_get` filled, or one with no entry.
        unsafe {
            let view = &mut *view;
            let Some(entry) = view.entry.as_ref() else {
                return Ok(false);
            };
            if let Some(release) = entry.release
                && !release(view.obj, view)
            {
                return Ok(false);
            }
            let obj = std::mem::replace(&mut view.obj, value::Q_NIL);
            if !value::is_special_const(obj) {
                super::handles::unpin(obj);
            }
            super::alloc::xfree(view.components.cast());
        }
        Ok(true)
    }

    fn rb_memory_view_init_as_byte_array(
        view: *mut MemoryView,
        obj: Value,
        data: *mut c_void,
        len: isize,
        readonly: bool,
    ) -> bool {
        // SAFETY: the caller's view. Its entry is `rb_memory_view_get`'s to
        // write, and stays what it was.
        unsafe {
            let entry = (&raw const (*view).entry).read();
            view.write(MemoryView {
                obj,
                data,
                byte_size: len,
                readonly,
                format: std::ptr::null(),
                item_size: 1,
                components: std::ptr::null_mut(),
                components_len: 0,
                ndim: 1,
                shape: std::ptr::null(),
                strides: std::ptr::null(),
                sub_offsets: std::ptr::null(),
                private_data: std::ptr::null_mut(),
                entry,
            });
        }
        Ok(true)
    }

    fn rb_memory_view_is_row_major_contiguous(view: *const MemoryView) -> bool {
        // SAFETY: a filled-in view.
        let (view, strides) = unsafe { (&*view, dims((*view).strides, (*view).ndim)) };
        let Some(strides) = strides else {
            return Ok(true);
        };
        if let [only] = strides {
            return Ok(*only == view.item_size);
        }
        // SAFETY: as above.
        let shape = unsafe { dims(view.shape, view.ndim) }.unwrap_or_default();
        Ok(contiguous(view.item_size, shape.iter().zip(strides).rev()))
    }

    fn rb_memory_view_is_column_major_contiguous(view: *const MemoryView) -> bool {
        // SAFETY: a filled-in view.
        let (view, strides, shape) = unsafe {
            let view = &*view;
            (view, dims(view.strides, view.ndim), dims(view.shape, view.ndim))
        };
        Ok(match (strides, shape) {
            (Some([only]), _) => *only == view.item_size,
            (Some(strides), shape) => {
                contiguous(view.item_size, shape.unwrap_or_default().iter().zip(strides))
            }
            (None, _) if view.ndim == 1 => true,
            (None, None) => false,
            // Rows and columns are one order when a single dimension varies.
            (None, Some(shape)) => shape.iter().filter(|extent| **extent > 1).count() < 2,
        })
    }

    fn rb_memory_view_fill_contiguous_strides(
        ndim: isize,
        item_size: isize,
        shape: *const isize,
        row_major: bool,
        strides: *mut isize,
    ) -> () {
        let n = usize::try_from(ndim).unwrap_or(0);
        let mut stride = item_size;
        for i in 0..n {
            let i = if row_major { n - 1 - i } else { i };
            // SAFETY: both arrays have a number for each dimension.
            unsafe {
                strides.add(i).write(stride);
                stride = stride.wrapping_mul(shape.add(i).read());
            }
        }
        Ok(())
    }

    fn rb_memory_view_parse_item_format(
        format: *const c_char,
        members: *mut *mut Component,
        n_members: *mut usize,
        err: *mut *const c_char,
    ) -> isize {
        // SAFETY: the caller's pointers, each NULL or its own.
        Ok(unsafe { parse_into(format, members, n_members, err) })
    }

    fn rb_memory_view_item_size_from_format(
        format: *const c_char,
        err: *mut *const c_char,
    ) -> isize {
        let null = std::ptr::null_mut();
        // SAFETY: as above.
        Ok(unsafe { parse_into(format, null, std::ptr::null_mut(), err) })
    }

    fn rb_memory_view_prepare_item_desc(view: *mut MemoryView) -> () {
        // SAFETY: a filled-in view.
        unsafe { describe_items(&mut *view) }
    }

    fn rb_memory_view_get_item_pointer(
        view: *mut MemoryView,
        indices: *const isize,
    ) -> *mut c_void {
        // SAFETY: a filled-in view, and an index for each dimension.
        Ok(unsafe { item_pointer(&*view, indices) })
    }

    fn rb_memory_view_extract_item_members(
        item: *const c_void,
        members: *const Component,
        n: usize,
    ) -> Value {
        // SAFETY: the caller's element, and the components that describe it.
        unsafe { read_members(item, members, n) }
    }

    fn rb_memory_view_get_item(view: *mut MemoryView, indices: *const isize) -> Value {
        // SAFETY: as `rb_memory_view_get_item_pointer`.
        unsafe {
            let view = &mut *view;
            let item = item_pointer(view, indices);
            if view.format.is_null() {
                return Ok(value::fixnum(i64::from(item.cast::<u8>().read()) as _));
            }
            describe_items(view)?;
            read_members(item, view.components, view.components_len)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offsets(format: &str) -> (usize, Vec<(char, usize, usize)>) {
        let (total, members) = parse_format(format.as_bytes()).expect("a format it can read");
        let members = members
            .iter()
            .map(|m| (m.format as u8 as char, m.offset, m.repeat))
            .collect();
        (total, members)
    }

    /// The answers are those of ruby's own `test_memory_view.rb`.
    #[test]
    fn a_format_is_read_as_ruby_reads_it() {
        let packed = vec![('c', 0, 1), ('c', 1, 2), ('f', 3, 3), ('d', 17, 1)];
        assert_eq!(offsets("cc2f3x2d"), (25, packed.clone()));
        assert_eq!(offsets("c c2 f3 x2 d"), (25, packed));
        assert_eq!(
            offsets("|ccc2f3x2d4cq!<"),
            (
                72,
                vec![
                    ('c', 0, 1),
                    ('c', 1, 1),
                    ('c', 2, 2),
                    ('f', 4, 3),
                    ('d', 24, 4),
                    ('c', 56, 1),
                    ('q', 64, 1),
                ],
            )
        );
    }

    #[test]
    fn a_wrong_item_is_named_by_its_place() {
        assert_eq!(parse_format(b"ccc4a"), Err(4));
        assert_eq!(parse_format(b"c!"), Err(0));
        assert_eq!(parse_format(b"is<>"), Err(1));
        assert_eq!(parse_format(b"q99999999999999999999"), Err(0));
    }

    #[test]
    fn the_kind_decides_the_byte_order_before_the_mark_does() {
        let little = |format: &str| parse_format(format.as_bytes()).unwrap().1[0].little_endian_p;
        assert!(!little("n") && !little("G") && !little("S>"));
        assert!(little("v") && little("E") && little("S<"));
    }
}

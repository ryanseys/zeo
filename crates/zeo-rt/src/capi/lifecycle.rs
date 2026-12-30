//! `zeo_rt_main`: the emitted C `main`'s tail call. Ports the generated
//! `main` sequence step for step -- registration (`register_program`), the
//! big-stack `run_main` around the compiled toplevel, `at_exit`, finalizers,
//! and the exit-status match -- and OWNS argv: under an emitted C `main`,
//! `std::env::args()` is empty on musl, so the seeds read the stash here.

use crate::RubyValue;
use std::ffi::{CStr, c_char};
use std::mem::MaybeUninit;
use zeo_abi::ClassId;
use zeo_abi::abi::{ProgramDesc, STATUS_OK, STATUS_SIGNAL};

/// The whole program: returns the process exit status for the emitted
/// `main` to return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_main(
    argc: i32,
    argv: *const *const c_char,
    prog: *const ProgramDesc,
) -> i32 {
    let status = unsafe { main_inner(argc, argv, prog) };
    // This RETURNS to the emitted C `main`, which is past everything that
    // would otherwise write the buffer out (see `exec::flush_stdio`).
    crate::exec::flush_stdio();
    status
}

unsafe fn main_inner(argc: i32, argv: *const *const c_char, prog: *const ProgramDesc) -> i32 {
    crate::mark_sole_thread();
    crate::gc::configure_from_env();
    let args: Vec<String> = (0..usize::try_from(argc).unwrap_or(0))
        .map(|i| {
            unsafe { CStr::from_ptr(*argv.add(i)) }
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    crate::exec::stash_cli_args(args);

    let desc = unsafe { &*prog };
    unsafe { super::registry::register_program(desc) };
    if let Some(init) = desc.unit_init {
        unsafe { init() };
    }
    // A program that can `eval` names the compiler's installer, and only
    // such a program links the compiler at all -- see `ProgramDesc`.
    if let Some(install) = desc.eval_install {
        unsafe { install() };
    }

    let toplevel = desc.toplevel;
    let result = crate::run_main(move || {
        let mut out = MaybeUninit::<RubyValue>::uninit();
        if unsafe { toplevel(out.as_mut_ptr().cast()) } == STATUS_OK {
            let v = unsafe { out.assume_init() };
            super::leakcheck::consumed(&v);
            Ok(v)
        } else {
            Err(crate::signal::take_pending()
                .expect("the toplevel answered STATUS_SIGNAL with an empty pending slot"))
        }
    });
    let end = crate::exec::end_program(result);
    crate::run_finalizers();
    crate::capi_hooks::run_vm_at_exit();
    crate::gc::check_at_exit();
    super::leakcheck::check_at_exit();
    end.exit_status()
}

/// `Kernel#at_exit`'s registration half: the handler proc is MOVED in.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_at_exit_register(handler: *mut RubyValue) {
    crate::at_exit_register(unsafe { std::ptr::read(handler) });
}

/// The alias check for ONE source name -- raises `NameError` for a source
/// that resolves nowhere. Emitted at a class body's end for the aliases that
/// body wrote itself (never another stream's), and at the head of toplevel
/// for rows no body site claims. Status only; no value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_validate_alias_source(
    cid: u32,
    name: *const u8,
    len: usize,
) -> i32 {
    super::dispatch::caught(|| {
        let bytes = unsafe { std::slice::from_raw_parts(name, len) };
        let old = crate::Symbol::intern(std::str::from_utf8(bytes).expect("alias names are utf8"));
        match crate::validate_alias_source(ClassId(cid), old) {
            Ok(()) => STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                STATUS_SIGNAL
            }
        }
    })
}

//! Value-builtin subclasses: `class Stack < Array`, `class Tag < String`,
//! `class Counter < Hash`.
//!
//! A subclass of an instantiable value builtin is ONE generic `ValueSubclass`
//! RObj wrapping a `RubyValue` PAYLOAD of the root kind (an `Array`/`String`/
//! `Hash` handle) plus name-keyed user ivars -- the same "one native type, many
//! class ids" shape the exception hierarchy uses (`exception::RubyException`),
//! rather than a per-class generated struct. Inherited builtin methods run
//! against the payload through the `send_in` payload bridge; the subclass's own
//! `def`s register as `define_method` deltas (dynamic self), exactly like an
//! exception subclass.
//!
//! EVERY built-in class is a root, because nothing about the bridge is
//! Array/String/Hash-specific: the payload is just a `RubyValue`. The list
//! started as an allowlist and grew one hand-added entry at a time --
//! `StringScanner`, `StringIO`, `File`, `Set`, `Enumerator`, `Time`,
//! `Thread`, ... -- which meant a gem subclassing anything nobody had thought
//! of got a compile error naming zeo. `zeo_abi::NOT_PAYLOAD_ROOTS` holds the
//! exceptions instead: the builtins whose subclass is a DIFFERENT native
//! shape (`Class`/`Module` have no per-value dispatch to hang a payload on,
//! `Struct` subclasses are generated structs, the immediates have no
//! instances at all).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use parking_lot::Mutex;
use zeo_abi::{ARRAY_CLASS, ClassId, HASH_CLASS, STRING_CLASS};

use crate::dispatch::{
    ClassRegistry, ConstructorFn, RObj, RubyObject, ancestors_of_value, has_instance_method,
    run_initialize,
};
use crate::signal::Signal;
use crate::symbol::Symbol;
use crate::value::RubyValue;
use crate::{array_new, hash_new, string_new};

/// The single native type behind every value-builtin subclass instance,
/// distinguished by its `class_id`. `root` is the builtin whose methods it
/// inherits (`Array`/`String`/`Hash`); `payload` holds the wrapped value (a
/// `Mutex` so the whole handle can be RE-SEATED by `super`/`replace`/a rebuilt
/// collection, while ordinary in-place mutation goes through the payload's own
/// inner `Arc<Mutex<…>>` and never takes this outer lock). User ivars are
/// name-keyed (insertion-ordered), like `RubyException`.
pub struct ValueSubclass {
    /// Atomic so a `Ractor` move can retag the husk to `Ractor::MovedObject`
    /// in place (`retag_moved`); relaxed loads everywhere else.
    class_id: AtomicU32,
    root: ClassId,
    frozen: AtomicBool,
    payload: Mutex<RubyValue>,
    ivars: Mutex<Vec<(String, RubyValue)>>,
}

impl ValueSubclass {
    /// Allocates directly as the trait-object handle every caller stores.
    fn alloc(class_id: ClassId, root: ClassId, payload: RubyValue) -> RObj {
        let o: RObj = Arc::new(ValueSubclass {
            class_id: AtomicU32::new(class_id.0),
            root,
            frozen: AtomicBool::new(false),
            payload: Mutex::new(payload),
            ivars: Mutex::new(Vec::new()),
        });
        crate::gc::record_object(&o);
        o
    }

    fn store_ivar(&self, name: &str, v: RubyValue) {
        let mut ivars = self.ivars.lock();
        match ivars.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = v,
            None => ivars.push((name.to_string(), v)),
        }
    }
}

impl RubyObject for ValueSubclass {
    fn class_id(&self) -> ClassId {
        ClassId(self.class_id.load(Ordering::Relaxed))
    }
    fn retag_moved(&self) -> bool {
        self.class_id
            .store(zeo_abi::RACTOR_MOVED_OBJECT_CLASS.0, Ordering::Relaxed);
        true
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_rc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed)
    }
    fn set_frozen(&self) {
        self.frozen.store(true, Ordering::Relaxed);
    }
    fn gc_visit(&self, out: &mut Vec<RubyValue>, take: bool) {
        // The wrapped value AND the ivars. The payload is the reference a
        // `class Sub < Array` closes a cycle through: the Array it holds is
        // a registered node in its own right, and it holds the wrapper back.
        let mut payload = self.payload.lock();
        out.push(if take {
            std::mem::replace(&mut *payload, RubyValue::Nil)
        } else {
            payload.clone()
        });
        drop(payload);
        let mut ivars = self.ivars.lock();
        if take {
            out.extend(std::mem::take(&mut *ivars).into_iter().map(|(_, v)| v));
        } else {
            out.extend(ivars.iter().map(|(_, v)| v.clone()));
        }
    }

    fn ivar_values(&self) -> Vec<RubyValue> {
        self.ivars.lock().iter().map(|(_, v)| v.clone()).collect()
    }
    fn ivar_pairs(&self) -> Vec<(String, RubyValue)> {
        self.ivars
            .lock()
            .iter()
            .map(|(k, v)| (format!("@{k}"), v.clone()))
            .collect()
    }
    fn ivar_get_named(&self, name: &str) -> Option<RubyValue> {
        self.ivars
            .lock()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }
    fn ivar_set_named(&self, name: &str, v: RubyValue) -> bool {
        self.store_ivar(name, v);
        true
    }
    fn dup_object(&self, copy_frozen: bool) -> RObj {
        // Deep-copy the payload (a fresh collection with the same elements), so
        // `dup`/`clone` yield an independent subclass instance -- CRuby's shallow
        // rule for the wrapped container.
        // INFALLIBLE: a value-subclass payload is always Str/Array/Hash,
        // whose dup arms never raise.
        let payload = self
            .payload
            .lock()
            .dup_value(false)
            .expect("value-subclass payloads are copyable collections");
        Arc::new(ValueSubclass {
            class_id: AtomicU32::new(self.class_id.load(Ordering::Relaxed)),
            root: self.root,
            frozen: AtomicBool::new(copy_frozen && self.is_frozen()),
            payload: Mutex::new(payload),
            ivars: Mutex::new(self.ivars.lock().clone()),
        })
    }
    fn builtin_payload(&self) -> Option<RubyValue> {
        Some(self.payload.lock().clone())
    }
    fn builtin_root(&self) -> Option<ClassId> {
        Some(self.root)
    }
    fn set_builtin_payload(&self, v: RubyValue) -> bool {
        *self.payload.lock() = v;
        true
    }
}

/// Whether `id` is an instantiable value-builtin payload root --
/// EVERY built-in class except the shapes `zeo_abi::NOT_PAYLOAD_ROOTS`
/// names, which is where the rule and its exceptions live (one list, shared
/// with the compiler's subclassable gate, so two hand-maintained copies
/// cannot drift).
///
/// Nothing about the bridge is Array/String/Hash-specific -- the payload is
/// just a `RubyValue`, and for `StringScanner` it is the `RubyValue::Object`
/// holding the native scanner. That is why the rule can be "all of them":
/// an `empty_payload` arm below is an IMPROVEMENT on the default `nil`, not
/// a prerequisite.
pub fn is_payload_root(id: ClassId) -> bool {
    zeo_abi::is_payload_root(id)
}

/// Whether a builtin method found on `anc` belongs to the PAYLOAD of a value
/// subclass whose root is `root`, rather than to the boxed object.
///
/// The root itself always does. So does a builtin SUPERCLASS of the root:
/// `File`'s payload is what `IO#read` reads, and aws-sdk's `ManagedFile <
/// File` inherits every one of its methods from `IO`. Included modules and
/// `Object`/`Kernel` never do -- `Stack.new.class` must answer `Stack`, not
/// `Array`, and `class` resolves on `Object`.
///
/// A no-op for the roots whose superclass is already `Object` (every one but
/// `File`).
/// The rows a payload root's table only RE-EXPORTS from `Kernel`
/// (`inherited_row!(kernel, ..)`) and that read the receiver's own
/// identity rather than its contents: CRuby's `rb_obj_dup`/`rb_obj_clone`
/// allocate through `rb_obj_class(obj)`, and `freeze` marks the object
/// itself. Handing those the PAYLOAD copies or freezes the wrapped value
/// instead -- `S.new("x").dup.class` answered `String`, and
/// `s.freeze.frozen?` answered false.
/// answers the Kernel row itself, to run against the WRAPPER -- which is
/// what the re-export means and what the payload root's own row cannot do
/// (its receiver downcast rejects a boxed subclass).
pub fn wrapper_row(name: Symbol) -> Option<crate::builtins::BuiltinMethodFn> {
    use crate::symbol::wk;
    let re_exported = name == wk::rt_dup()
        || name == wk::rt_clone()
        || name == wk::rt_freeze()
        || name == wk::rt_initialize_copy();
    re_exported
        .then(|| crate::builtins::kernel::lookup(name.name_str()))
        .flatten()
}

pub fn payload_owns(root: ClassId, anc: ClassId) -> bool {
    if root == anc {
        return true;
    }
    let mut at = root;
    while let Some(parent) = builtin_superclass(at) {
        if parent == zeo_abi::OBJECT_CLASS {
            return false;
        }
        if parent == anc {
            return true;
        }
        at = parent;
    }
    false
}

fn builtin_superclass(id: ClassId) -> Option<ClassId> {
    let i = (id.0 as usize).checked_sub(1)?;
    zeo_abi::BUILTINS.get(i)?.superclass
}

/// Allocate a value-subclass instance of `class_id` directly around `payload`,
/// bypassing `initialize` -- `Marshal.load`'s `C`-tag path, which seats the
/// deserialized builtin body itself. `None` when `class_id` isn't a value
/// subclass (no payload root in its ancestry).
pub fn marshal_alloc(class_id: ClassId, payload: RubyValue) -> Option<RObj> {
    let root = value_root_of(class_id)?;
    Some(ValueSubclass::alloc(class_id, root, payload))
}

/// The payload root a value-subclass id inherits from -- the first payload-root
/// builtin in its linearized ancestry (so a multi-level `B < A < Array` finds
/// `Array`). `None` for a non-value-subclass.
pub fn value_root_of(class_id: ClassId) -> Option<ClassId> {
    ancestors_of_value(class_id)
        .iter()
        .copied()
        .find(|&a| is_payload_root(a))
}

/// Register a user value-builtin subclass: just the name + linearized
/// ancestors + the shared `value_subclass_construct` constructor. It installs NO
/// methods -- inherited builtin behavior comes through the `send_in` payload
/// bridge, and the subclass's own `def`s register as `define_method` deltas.
pub fn register_value_subclass(
    registry: &mut ClassRegistry,
    id: ClassId,
    name: &str,
    ancestors: Vec<ClassId>,
) {
    registry.register(
        id,
        name,
        false,
        ancestors,
        Some(value_subclass_construct as ConstructorFn),
    );
}

/// The CLASS methods a value subclass inherits from its payload root:
/// `DOSTime.local(...)`, `IOBuffer.open(...)`, `Tags[1, 2]`. Nothing copies a
/// builtin's class-method TABLE rows onto a subclass's registry entry the way
/// materialization copies a user `def self.x`, so without this the root's
/// constructors are simply invisible -- and rubyzip's `DOSTime.from_time`
/// calls the inherited `local` directly.
///
/// Only the ROOT's own table, never the whole ancestry: every class has
/// `Object`/`Kernel` above it, and letting those tables answer here would give
/// each of them class methods CRuby's singleton chain never reaches.
pub fn root_class_method_target(class_id: ClassId, name: &str) -> Option<ClassId> {
    let root = value_root_of(class_id)?;
    if root == class_id {
        return None;
    }
    // NEVER `new`: construction belongs to `Class#new` and `constructor_of`,
    // which is also what decides a class has NO allocator. `Process::Waiter`
    // is a Thread subclass whose `new` CRuby undefs, and answering it here
    // would build one instead of raising.
    if name == "new" {
        return None;
    }
    // A private row (`Time._load`) stays unreachable, exactly as an inherited
    // private class method is in CRuby.
    if crate::builtins::builtin_class_method_is_private(root, name) {
        return None;
    }
    // The IO family reads the RECEIVER itself -- `open`/`for_fd` ask whether it
    // descends from File to decide whether the first argument is a path or a
    // descriptor, and they, `pipe` and `popen` tag the handle with it. This
    // path substitutes the root as the receiver, which would answer the wrong
    // question, so they are left to the builtin-ancestry walk that passes the
    // real receiver through.
    if root == zeo_abi::IO_CLASS {
        return None;
    }
    crate::builtins::class_method_table(root)
        .and_then(|lookup| lookup(name))
        .map(|_| root)
}

/// Run a class method inherited from the payload root. A row marked `allocs`
/// comes back re-tagged as the SUBCLASS, because that row allocates through the
/// receiver class -- `DOSTime.local(...)` is a `DOSTime`. Everything else
/// passes through untouched, so `Managed.read(path)` still answers a String,
/// `Traced.current` still answers the `Thread` that already exists, and
/// `Seq.produce {}` still answers a plain `Enumerator`.
///
/// The marker lives on the row, which is where CRuby keeps the same knowledge:
/// every class-method C function receives the real receiver as `klass` and
/// decides for itself, so `rb_ary_s_create` threads it while
/// `enumerator_s_produce` and `thread_s_current` ignore it. zeo needs the
/// answer OUT here only because a value-builtin payload carries no class id of
/// its own. See `zeo_dsl::MethodDef::allocs`.
pub fn call_root_class_method(
    class_id: ClassId,
    root: ClassId,
    name: &str,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let table = crate::builtins::class_method_table(root)
        .expect("root_class_method_target proved the table exists");
    let f = table(name).expect("root_class_method_target proved the row exists");
    let result = f(&RubyValue::Class(root), args, block)?;
    match crate::builtins::builtin_class_method_allocs(root, name) && result.class_id() == root {
        true => Ok(RubyValue::Object(ValueSubclass::alloc(
            class_id, root, result,
        ))),
        false => Ok(result),
    }
}

/// A builtin root whose class-method rows ALREADY allocate through the
/// receiver class, so a subclass inherits them by simply being passed along.
///
/// `Date` is the shape: `RDate::new(jdn, class_of(recv))` threads the receiver
/// exactly as the equivalent CRuby function threads `klass`, and an `RDate`
/// carries its class id directly -- so there is no payload to wrap and nothing
/// to re-tag afterwards. That makes it the OPPOSITE of a payload root, where
/// the row cannot express the tag and the wrapper has to add it.
///
/// `None` for a root itself: its own rows are found the ordinary way. A
/// builtin SUBCLASS of one -- `DateTime` -- does reach here, for the class
/// methods it does not redeclare (`DateTime.today` is `Date`s row, called with
/// `DateTime` as the receiver so it allocates a `DateTime`).
///
/// `Process::Waiter` is not one: ruby undefines its `new`, and a waiter is
/// made only by `Process.detach`.
pub fn recv_honouring_root(class_id: ClassId) -> Option<ClassId> {
    if class_id == zeo_abi::PROCESS_WAITER_CLASS {
        return None;
    }
    [
        zeo_abi::DATE_CLASS,
        zeo_abi::PROC_CLASS,
        zeo_abi::THREAD_CLASS,
    ]
    .into_iter()
    .find(|&root| class_id != root && ancestors_of_value(class_id).contains(&root))
}

/// Register a user subclass of a receiver-honouring root -- today
/// `class DateTimeWithOffset < DateTime`. The root's own `new` row builds the
/// instance and tags it with the receiver class, so there is nothing else to
/// install; the subclass's `def`s arrive as `RubyValue`-self deltas.
pub fn register_recv_honouring_subclass(
    registry: &mut ClassRegistry,
    id: ClassId,
    name: &str,
    ancestors: Vec<ClassId>,
) {
    registry.register(
        id,
        name,
        false,
        ancestors,
        Some(recv_honouring_construct as ConstructorFn),
    );
}

/// The `ConstructorFn` for a receiver-honouring subclass: the root's own `new`
/// row, called with the SUBCLASS as receiver so its `class_of(recv)` tags the
/// result correctly.
///
/// No `initialize` runs afterwards, and that is CRuby's shape rather than an
/// omission: `Date.new` IS `Date.civil`, a class-method constructor that
/// allocates directly and never routes through `initialize`, so a subclass
/// defining one does not get it called here either. `Thread.new` does run
/// `initialize`, and its own row is what does it.
fn recv_honouring_construct(
    class_id: ClassId,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let root = recv_honouring_root(class_id)
        .expect("register_recv_honouring_subclass proved the root is in the ancestry");
    let table = crate::builtins::class_method_table(root)
        .expect("a receiver-honouring root has a class-method table");
    let ctor = table("new").expect("a receiver-honouring root has a `new` constructor");
    ctor(&RubyValue::Class(class_id), args, block)
}

/// An empty payload of `root`'s kind -- the pre-`initialize` default for the
/// user-`initialize` path (a `super` then re-seats it). Each payload root has a
/// real empty form; nothing else is a payload root.
fn empty_payload(root: ClassId) -> RubyValue {
    match root {
        ARRAY_CLASS => RubyValue::Array(array_new(Vec::new())),
        STRING_CLASS => RubyValue::Str(string_new(String::new())),
        HASH_CLASS => RubyValue::Hash(hash_new(Vec::new())),
        // A scanner over the empty string -- built through the root's own
        // constructor, since the native object isn't a `RubyValue` variant.
        // Built through the root's own constructor: the native object is not
        // a `RubyValue` variant, so there is nothing to spell directly.
        // `Pathname` joins these two: its constructor takes one string, and
        // the empty path is a real Pathname (`Pathname.new("")` is legal, and
        // answers `""` from `to_s`). A subclass with its own `initialize`
        // re-seats it through `super`, which replaces the stored path in place.
        zeo_abi::STRING_SCANNER_CLASS | zeo_abi::STRINGIO_CLASS | zeo_abi::PATHNAME_CLASS => {
            let empty = RubyValue::Str(string_new(String::new()));
            construct_root_payload(root, &[empty], None).unwrap_or(RubyValue::Nil)
        }
        // A File has no empty form -- opening one needs a path. A subclass
        // with its own `initialize` seats the real payload through `super`,
        // which is the only way to get a File in the first place.
        zeo_abi::FILE_CLASS => RubyValue::Nil,
        // An Enumerator has no empty form either: `Enumerator.new` without a
        // block is an ArgumentError, because the block IS the sequence. Same
        // `File` shape -- a subclass's own `initialize` seats the real payload
        // through `super() { |y| ... }`, which is the only way to get one.
        zeo_abi::ENUMERATOR_CLASS => RubyValue::Nil,
        // `Time.new` with no arguments IS the empty form -- it answers `now`,
        // exactly as CRuby's does.
        zeo_abi::TIME_CLASS => construct_root_payload(root, &[], None).unwrap_or(RubyValue::Nil),
        // `Queue.new` takes no arguments, so an empty queue IS the empty form.
        // A subclass that writes its own `initialize` still calls `super()`
        // and gets this same queue back.
        // `Queue.new`, `Mutex.new` and `Monitor.new` all take no arguments, so
        // the empty form is a real one -- and a subclass that writes its own
        // `initialize` still calls `super()` and gets the same object back.
        // These three are what a gem subclasses to bolt a lock onto its own
        // state (`class Registry < Monitor`), so the payload is the point.
        zeo_abi::QUEUE_CLASS | zeo_abi::MUTEX_CLASS | zeo_abi::MONITOR_CLASS => {
            construct_root_payload(root, &[], None).unwrap_or(RubyValue::Nil)
        }
        // `SizedQueue.new` needs a maximum, and no maximum is the right one to
        // invent -- so this is the `File` shape: the subclass's own
        // `initialize` seats the real queue through `super(max)`, and a
        // subclass that never calls `super` fails loudly instead of quietly
        // holding a queue sized by the compiler.
        zeo_abi::SIZED_QUEUE_CLASS => RubyValue::Nil,
        // A `Dir` needs a directory that exists, and inventing one would mean
        // opening a path the program never named -- the `File` shape again.
        zeo_abi::DIR_CLASS => RubyValue::Nil,
        // The IO family, `OpenSSL::SSL::SSLSocket` and `OpenSSL::Cipher`: no
        // descriptor, peer or algorithm can be conjured, so every one of these
        // is the `File` shape -- the subclass's own `initialize` seats the real
        // payload through `super`, which is why it was subclassed at all.
        zeo_abi::IO_CLASS
        | zeo_abi::BASIC_SOCKET_CLASS
        | zeo_abi::IP_SOCKET_CLASS
        | zeo_abi::SOCKET_CLASS
        | zeo_abi::TCPSOCKET_CLASS
        | zeo_abi::UDP_SOCKET_CLASS
        | zeo_abi::UNIX_SOCKET_CLASS
        | zeo_abi::OPENSSL_SSL_SOCKET_CLASS
        | zeo_abi::OPENSSL_CIPHER_CLASS
        | zeo_abi::OPENSSL_DIGEST_CLASS
        // A blockless `Fiber` cannot be built either -- the block is the body.
        | zeo_abi::FIBER_CLASS => RubyValue::Nil,
        // `Range.new` demands both endpoints, so there is no empty form here
        // either -- the `File` shape again.
        zeo_abi::RANGE_CLASS => RubyValue::Nil,
        // `Zlib::Inflate.new` with no arguments is a real empty form (a
        // stream with the default window bits).
        zeo_abi::ZLIB_INFLATE_CLASS => {
            construct_root_payload(root, &[], None).unwrap_or(RubyValue::Nil)
        }
        // `TCPServer` needs an address to bind -- the `File` shape: the
        // subclass's own `initialize` seats the real payload through `super`.
        zeo_abi::TCPSERVER_CLASS => RubyValue::Nil,
        zeo_abi::SET_CLASS => construct_root_payload(root, &[], None).unwrap_or(RubyValue::Nil),
        // `Regexp.new("")` is a real regexp -- `//`, which matches everywhere --
        // so the empty form exists and a subclass that never calls `super`
        // still holds a usable pattern. verbal_expressions builds its source
        // in `initialize` and seats it with `super(src, flags)`.
        zeo_abi::REGEXP_CLASS => {
            let empty = RubyValue::Str(string_new(String::new()));
            construct_root_payload(root, &[empty], None).unwrap_or(RubyValue::Nil)
        }
        // The NULL pointer -- `FFI::Pointer.new(0)` / `AutoPointer.new(0)`,
        // whose `#null?` is true. A real empty form, so a subclass that
        // wraps its handle in its own `initialize` still holds a usable
        // pointer before its `super` re-seats one.
        zeo_abi::FFI_POINTER_CLASS | zeo_abi::FFI_AUTO_POINTER_CLASS => {
            construct_root_payload(root, &[RubyValue::Int(0)], None).unwrap_or(RubyValue::Nil)
        }
        // A zero-byte owned buffer -- `MemoryPointer.new(:char, 0)`. Real,
        // and re-seated by the subclass's own `super(type, count)`.
        zeo_abi::FFI_MEMORY_POINTER_CLASS => construct_root_payload(
            root,
            &[RubyValue::Symbol(Symbol::intern("char")), RubyValue::Int(0)],
            None,
        )
        .unwrap_or(RubyValue::Nil),
        _ => RubyValue::Nil,
    }
}

/// Build the root builtin's own value from constructor args -- reuses the
/// runtime's existing `Array.new`/`String.new`/`Hash.new` class method, so
/// `Stack.new(3)` seeds `[nil, nil, nil]` exactly as `Array.new(3)` does.
fn construct_root_payload(
    root: ClassId,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    // A `new` CLASS-METHOD row first, which most roots have. A root whose
    // `new` is a `ConstructorFn` instead has no such row on purpose:
    // `Pathname.new` is inherited from `Class` in CRuby, so listing it would
    // put it in `Pathname.singleton_methods(false)` where ruby has nothing.
    // Both spellings build the same value, so either serves here.
    if let Some(ctor) = crate::builtins::class_method_table(root).and_then(|t| t("new")) {
        return ctor(&RubyValue::Class(root), args, block);
    }
    // A root with neither is not an error: every built-in class is a payload
    // root now, and plenty have no constructor at all (`Ractor`, an abstract
    // socket, `OpenSSL::X509::Certificate`). Such a root simply has no empty
    // form -- the `File` shape -- so the caller keeps `nil` and the
    // subclass's own `initialize` seats the real payload through `super`.
    match crate::dispatch::constructor_of(root) {
        Some(ctor) => ctor(root, args, block),
        None => Ok(RubyValue::Nil),
    }
}

/// Whether user Ruby wrote an `initialize` this class answers with. The
/// frozen registry holds no entry at all for a class `Class.new(Hash) { def
/// initialize ... }` minted, so asking it alone reported "no initialize" and
/// the body never ran -- the payload came straight from the root constructor,
/// and every ivar the method would have set read back `nil`.
fn defines_initialize(class_id: ClassId) -> bool {
    let init = Symbol::intern("initialize");
    has_instance_method(class_id, init)
        || ancestors_of_value(class_id)
            .iter()
            .any(|&anc| crate::runtime_meta::overlay_has_instance_method(anc, init))
}

/// The `ConstructorFn` behind every value-builtin subclass. With a user
/// `initialize`, allocate an EMPTY payload and run it (a `super` re-seats via
/// `value_super`); without one, seed the payload directly from the root
/// constructor with the args (`Stack.new(3)` == `Array.new(3)`).
pub fn value_subclass_construct(
    class_id: ClassId,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let root = value_root_of(class_id).unwrap_or_else(|| {
        panic!(
            "no value payload root in ancestry of class id {}",
            class_id.0
        )
    });
    // An IO is an object already, one that can carry a subclass's id itself.
    if is_io_root(root) {
        return crate::builtins::io::construct_subclass(class_id, args, block);
    }
    if defines_initialize(class_id) {
        let handle = ValueSubclass::alloc(class_id, root, empty_payload(root));
        run_initialize(class_id, &handle, args, block)?;
        Ok(RubyValue::Object(handle))
    } else {
        let payload = construct_root_payload(root, args, block)?;
        Ok(RubyValue::Object(ValueSubclass::alloc(
            class_id, root, payload,
        )))
    }
}

fn is_io_root(root: ClassId) -> bool {
    matches!(root, zeo_abi::IO_CLASS | zeo_abi::FILE_CLASS)
}

/// [`value_super`] for a subclass of `IO` or `File`, whose instances are plain
/// handles with no payload to unwrap: the nearest row of the family runs on
/// the receiver itself.
fn io_super(
    recv: &RubyValue,
    mname: &str,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let row = ancestors_of_value(recv.class_id())
        .iter()
        .skip_while(|&&anc| !is_io_root(anc))
        .find_map(|&anc| crate::builtins::class_table(anc)?(mname));
    match row {
        Some(row) => row(recv, args, block),
        None => Err(crate::builtins::no_method_error!(
            "super: no superclass method '{mname}' for {}",
            crate::dispatch::describe_receiver(recv)
        )),
    }
}

/// `super` from a value-subclass method into the inherited builtin. A
/// `super` in `initialize` REBUILDS the payload from the args (`super(3)` ==
/// `Array.new(3)`); any other `super` runs the root builtin method against the
/// payload and re-wraps a self-return back to the subclass. The runtime
/// counterpart of codegen's HIR splice, needed because the inherited methods are
/// native (`class_table`), not registry entries.
pub fn value_super(
    recv: &RubyValue,
    mname: &str,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let obj = recv.as_object_unchecked();
    let Some(root) = obj.builtin_root() else {
        return io_super(recv, mname, args, block);
    };
    if mname == "initialize" {
        let seeded = construct_root_payload(root, args, block)?;
        obj.set_builtin_payload(seeded);
        return Ok(RubyValue::Nil);
    }
    let payload = obj
        .builtin_payload()
        .expect("value subclass carries a payload");
    let table = crate::builtins::class_table(root).expect("value payload root has a class_table");
    let f = table(mname).ok_or_else(|| {
        crate::builtins::no_method_error!("super: no superclass method '{mname}'")
    })?;
    let result = f(&payload, args, block)?;
    Ok(rewrap_self_return(result, &payload, &obj, mname))
}

/// The identity CONVERSIONS, which CRuby specifies to return a plain
/// base-class object when the receiver is a subclass -- unlike their
/// near-twins `to_ary`/`to_hash`, which return self and keep the subclass
/// (oracle-verified: `A.new.to_a` is an `Array` but `A.new.to_ary` is an `A`;
/// likewise `to_h` vs `to_hash`). They return the same handle a self-returning
/// mutator does, so the identity check below cannot tell them apart on its own.
const DEMOTING_CONVERSIONS: &[&str] = &["to_s", "to_str", "to_a", "to_h"];

/// Re-wrap a builtin method's return value back into the subclass when it
/// returned the SAME payload handle (a self-returning mutator like `push`/`<<`/
/// `concat`/`replace`) -- so `stack.push(1)` is a `Stack`, while `stack.map { }`
/// (a NEW array) stays a plain `Array`, matching CRuby with almost no method
/// allowlist: `DEMOTING_CONVERSIONS` is the one exception the handle identity
/// genuinely can't distinguish. Rewrapping those would not merely be a wrong
/// class -- a subclass whose `<=>` reads `o.to_s <=> to_s` would never reach
/// a plain String, and the user method would re-dispatch until the stack
/// overflowed.
pub fn rewrap_self_return(
    result: RubyValue,
    payload: &RubyValue,
    recv: &RObj,
    mname: &str,
) -> RubyValue {
    if DEMOTING_CONVERSIONS.contains(&mname) {
        return result;
    }
    match (value_identity(&result), value_identity(payload)) {
        (Some(a), Some(b)) if a == b => RubyValue::Object(recv.clone()),
        _ => result,
    }
}

/// The `Arc` identity of a payload-kind value (`Array`/`Hash`/`String`), for the
/// self-return check. A different `Arc` means a freshly-built collection.
fn value_identity(v: &RubyValue) -> Option<usize> {
    match v {
        RubyValue::Array(a) => Some(Arc::as_ptr(a) as usize),
        RubyValue::Hash(h) => Some(Arc::as_ptr(h) as usize),
        RubyValue::Str(s) => Some(Arc::as_ptr(s) as *const () as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::RubyValue;

    /// A payload root with no constructor at all must ANSWER, not panic.
    /// Every built-in class is a root, and several have no way to build
    /// an instance from nothing (`Ractor`, the abstract sockets,
    /// `OpenSSL::X509::Certificate`) -- those take the `File` shape, where
    /// the subclass's own `initialize` seats the payload through `super`.
    /// A panic here would surface at a user program's first `Sub.new`, far
    /// from the list that caused it.
    #[test]
    fn a_root_without_a_constructor_has_no_empty_form() {
        for &root in &[zeo_abi::RACTOR_CLASS, zeo_abi::BASIC_SOCKET_CLASS] {
            assert!(zeo_abi::is_payload_root(root));
            assert!(matches!(super::empty_payload(root), RubyValue::Nil));
        }
    }

    /// The denylist names real built-in CLASSES. A stale id there would
    /// silently re-refuse a shape that works.
    #[test]
    fn the_denylist_names_builtin_classes() {
        for &id in zeo_abi::NOT_PAYLOAD_ROOTS {
            assert!(!zeo_abi::is_payload_root(id), "{id:?} is still a root");
        }
    }
}

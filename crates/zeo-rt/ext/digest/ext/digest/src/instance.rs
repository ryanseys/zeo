//! `Digest::Instance` and `Digest::Class`: the framework an algorithm written
//! in Ruby, or in another library, plugs into. A class that defines `reset`,
//! `update` and `finish` gets the rest from here, each row calling those by
//! name. openssl's `OpenSSL::Digest` is the well-known one.
//!
//! zeo's own algorithms answer from `algorithm.rs` first.

use super::{hex, str};
use crate::encoding::ASCII_8BIT;
use crate::{RubyValue, Signal, Symbol, string_from_bytes};
use zeo_macros::{ruby_class, ruby_module};

fn send(recv: &RubyValue, name: &str, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    crate::dispatch::send_value(recv, Symbol::intern(name), args, None)
}

fn bytes_of(v: &RubyValue) -> Result<Vec<u8>, Signal> {
    let s = crate::builtins::convert::to_rstr(v)?;
    let bytes = s.lock().bytes().to_vec();
    Ok(bytes)
}

/// `finish` on the receiver itself, which spends its state.
fn finish(recv: &RubyValue) -> Result<Vec<u8>, Signal> {
    bytes_of(&send(recv, "finish", &[])?)
}

/// The digest of what the receiver holds, taken from a copy.
fn current(recv: &RubyValue) -> Result<Vec<u8>, Signal> {
    finish(&send(recv, "clone", &[])?)
}

/// The digest of `data` alone when it is given, leaving the receiver empty.
fn digest(recv: &RubyValue, data: Option<&RubyValue>) -> Result<Vec<u8>, Signal> {
    let Some(data) = data else {
        return current(recv);
    };
    send(recv, "reset", &[])?;
    send(recv, "update", std::slice::from_ref(data))?;
    finish_and_reset(recv)
}

fn finish_and_reset(recv: &RubyValue) -> Result<Vec<u8>, Signal> {
    let out = finish(recv)?;
    send(recv, "reset", &[])?;
    Ok(out)
}

/// What a method the algorithm has to supply raises until it does.
fn unimplemented(recv: &RubyValue, method: &str) -> Signal {
    crate::builtins::runtime_error!("{} does not implement {method}()", class_name(recv))
}

fn class_name(recv: &RubyValue) -> String {
    RubyValue::Class(recv.class_id()).to_display_string()
}

fn binary(bytes: Vec<u8>) -> RubyValue {
    RubyValue::Str(string_from_bytes(bytes, ASCII_8BIT))
}

/// `Digest::Class.digest(str, *args)`: `args` go to `new`.
fn class_digest(recv: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    let Some((data, rest)) = args.split_first() else {
        return Err(crate::builtins::arg_error!("no data given"));
    };
    let instance = send(recv, "new", rest)?;
    send(&instance, "digest", std::slice::from_ref(data))
}

ruby_module! {
    Instance = zeo_abi::DIGEST_INSTANCE_MODULE;

    // -- what an algorithm supplies --
    def "update" | "<<"(recv, _data) {
        Err(unimplemented(recv, "update"))
    }
    private def "finish"(recv) {
        Err(unimplemented(recv, "finish"))
    }
    def "reset"(recv) {
        Err(unimplemented(recv, "reset"))
    }
    def "block_length"(recv) {
        Err(unimplemented(recv, "block_length"))
    }

    // -- what it gets for that --
    def "digest_length"(recv) {
        Ok(RubyValue::Int(current(recv)?.len() as i64))
    }
    def "length" | "size"(recv) {
        send(recv, "digest_length", &[])
    }
    def "new"(recv) {
        send(&send(recv, "clone", &[])?, "reset", &[])
    }
    def "digest"(recv, data?) {
        Ok(binary(digest(recv, data)?))
    }
    def "digest!"(recv) {
        Ok(binary(finish_and_reset(recv)?))
    }
    def "hexdigest"(recv, data?) {
        Ok(str(hex(&digest(recv, data)?)))
    }
    def "hexdigest!"(recv) {
        Ok(str(hex(&finish_and_reset(recv)?)))
    }
    def "to_s"(recv) {
        send(recv, "hexdigest", &[])
    }
    def "inspect"(recv) {
        Ok(str(format!("#<{}: {}>", class_name(recv), hex(&current(recv)?))))
    }
    // Another digest compares by its raw bytes, a String by the hex form.
    def "=="(recv, other) {
        let is_digest = crate::dispatch::ancestors_of_value(other.class_id())
            .contains(&zeo_abi::DIGEST_INSTANCE_MODULE);
        let same = if is_digest {
            bytes_of(&send(recv, "digest", &[])?)? == bytes_of(&send(other, "digest", &[])?)?
        } else {
            match crate::builtins::convert::check_to_str(other)? {
                Some(theirs) => bytes_of(&send(recv, "to_s", &[])?)? == bytes_of(&theirs)?,
                None => false,
            }
        };
        Ok(RubyValue::Bool(same))
    }
}

ruby_class! {
    Class = zeo_abi::DIGEST_CLASS_CLASS < zeo_abi::OBJECT_CLASS;
    include zeo_abi::DIGEST_INSTANCE_MODULE;

    def self."digest" cfunc (recv, *args) {
        class_digest(recv, args)
    }
    def self."hexdigest" cfunc (recv, *args) {
        Ok(str(hex(&bytes_of(&class_digest(recv, args)?)?)))
    }
}

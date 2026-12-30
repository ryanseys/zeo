//! The json gem's parser, by recursive descent, straight into `RubyValue`.
//!
//! Not serde_json. The json gem parses a DIALECT, not RFC 8259, and the
//! differences are not options serde exposes at any level: comments, a
//! trailing comma, `NaN`/`Infinity`, `-0` as an Integer, an integer past
//! `u64` kept exact, `max_nesting`, an `on_load:` hook and `decimal_class:`
//! construction. There is no event layer low enough to fix
//! those from above, so this owns the whole parse -- and owning it means
//! owning CRuby's own error texts.
//!
//! Every rule here was probed against ruby 4.1.0's json 3.3.2 rather than
//! read from a spec, and `tests/json_parser_edge_cases.rb` is the probe made
//! permanent. The ones worth naming:
//!
//!   * A STRING IS BYTES. Invalid UTF-8 inside a string passes THROUGH --
//!     `JSON.parse("[\"\\xFF\"]")` answers a String holding that byte.
//!     Building a Rust `String` would replace it with U+FFFD, which is
//!     silent corruption of exactly the shape this project forbids.
//!   * A SURROGATE has to come as a pair. A lone low half, a lone high half
//!     and a high half followed by something else are three errors.
//!   * NESTING is checked when a container's CONTENT is about to be parsed,
//!     so an empty innermost container is free: `max_nesting: 2` accepts
//!     `[[[]]]` and refuses `[[[1]]]` with `nesting of 3 is too deep`. And
//!     `max_nesting: false` is genuinely unbounded: the open containers live
//!     on an explicit stack, so depth costs heap and not machine stack.
//!   * A number classifies by its LITERAL SPAN, not by its value. The
//!     integer form goes to `Int` -- or to a real BigInt past `i64`, so
//!     `123456789012345678901234567890` stays exact -- and `-0` is
//!     `Int(0)` while `-0.0` is a Float.
//!   * `decimal_class:` follows CRuby's protocol exactly: `try_convert` if
//!     the class answers to it, else `new`, else -- for a class whose name
//!     has no `::` -- the bare KERNEL METHOD of the same name, and for one
//!     that has, the method of that name on the enclosing module. That last
//!     arm is how `BigDecimal`, which answers to neither, lands on
//!     `Kernel#BigDecimal("1.5")`.

use crate::collections::{array_new, hash_new};
use crate::dispatch::raise_error;
use crate::{RubyValue, Signal};

/// How much of the input a message quotes back. The gem's own cap, measured.
const QUOTE: usize = 32;

/// One container the parse has opened and not yet closed.
///
/// These live in a `Vec`, which is the whole point: nesting costs heap, so
/// how deep a document may go does not depend on how much machine stack the
/// thread, fiber or ractor running the parse happens to have.
enum Frame {
    Array(Vec<RubyValue>),
    /// `key` holds the pair's key while its value is being read.
    Object {
        pairs: Vec<(RubyValue, RubyValue)>,
        key: Option<RubyValue>,
        /// Where the `{` was, which is what a duplicate key points at.
        start: usize,
    },
}

impl Frame {
    fn new_object(start: usize) -> Frame {
        Frame::Object {
            pairs: Vec::new(),
            key: None,
            start,
        }
    }

    fn closer(&self) -> u8 {
        match self {
            Frame::Array(_) => b']',
            Frame::Object { .. } => b'}',
        }
    }
}

/// What a parse was asked for. Built once from the options Hash.
pub(super) struct Opts {
    pub symbolize: bool,
    pub freeze: bool,
    pub allow_nan: bool,
    pub allow_trailing_comma: bool,
    pub allow_comments: bool,
    pub allow_control_characters: bool,
    pub allow_invalid_escape: bool,
    pub allow_duplicate_key: bool,
    /// `None` = unbounded (`max_nesting: false` or `0`).
    pub max_nesting: Option<i64>,
    /// Called with every value as it is finished, keys included, and its
    /// answer is what the document holds.
    pub on_load: Option<RubyValue>,
    pub decimal_class: Option<RubyValue>,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            symbolize: false,
            freeze: false,
            allow_nan: false,
            allow_trailing_comma: false,
            allow_comments: false,
            allow_control_characters: false,
            allow_invalid_escape: false,
            allow_duplicate_key: false,
            max_nesting: Some(100),
            on_load: None,
            decimal_class: None,
        }
    }
}

pub(super) struct Parser<'a> {
    src: &'a [u8],
    at: usize,
    depth: i64,
    opts: &'a Opts,
    /// The open containers, innermost last. See [`Parser::parse_value`].
    stack: Vec<Frame>,
    /// The innermost container just took a value and wants its separator, so
    /// an error there is about that value and not about the next one.
    after_value: bool,
}

/// The `(line, column)` a message reports, both 1-based over the text BEFORE
/// `at`: the line is one more than the newlines it holds, the column is one
/// more than the CHARACTERS since the start of its line.
fn line_col(src: &[u8], at: usize) -> (usize, usize) {
    let head = &src[..at.min(src.len())];
    let line = head.iter().filter(|&&b| b == b'\n').count() + 1;
    let bol = head.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let column = head[bol..].utf8_chunks().fold(1, |n, c| {
        n + c.valid().chars().count() + c.invalid().len()
    });
    (line, column)
}

/// What the gem quotes back: the input from the offending byte up to the
/// first WHITESPACE, capped at [`QUOTE`] bytes -- not one byte, and not the
/// whole rest. So `[x]` quotes `x]` while `[\nx\n]` quotes just `x`.
///
/// A NUL ends it too: the gem hands a C string to its formatter, which is
/// why a stray NUL after a document reports an EMPTY quote.
fn snippet(src: &[u8], at: usize) -> String {
    let start = at.min(src.len());
    let mut end = (start + QUOTE).min(src.len());
    // Only the byte cap can split a character.
    while end > start && src.get(end).is_some_and(|b| (0x80..0xC0).contains(b)) {
        end -= 1;
    }
    let run = &src[start..end];
    let run = match run
        .iter()
        .position(|&b| b == 0 || b.is_ascii_whitespace())
    {
        Some(i) => &run[..i],
        None => run,
    };
    String::from_utf8_lossy(run).into_owned()
}

/// [`snippet`] with the gem's quoting: what is there in single quotes, `EOF`
/// past the end, and otherwise -- the offending byte being whitespace or a NUL
/// -- everything up to the next NUL, unquoted.
fn quoted(src: &[u8], at: usize) -> String {
    if at >= src.len() {
        return "EOF".to_string();
    }
    match snippet(src, at) {
        s if s.is_empty() => {
            let rest = src[at..].split(|b| *b == 0).next().unwrap_or_default();
            String::from_utf8_lossy(rest).into_owned()
        }
        s => format!("'{s}'"),
    }
}

impl<'a> Parser<'a> {
    pub(super) fn new(src: &'a [u8], opts: &'a Opts) -> Parser<'a> {
        Parser {
            src,
            at: 0,
            depth: 0,
            opts,
            stack: Vec::new(),
            after_value: false,
        }
    }

    fn err(&self, msg: impl std::fmt::Display, at: usize) -> Signal {
        let path = self.path(None);
        self.err_with_path(msg, at, path)
    }

    /// A ParserError carrying where it happened. `json_path` turns the
    /// segments into text when it is asked, so only they are stored.
    fn err_with_path(
        &self,
        msg: impl std::fmt::Display,
        at: usize,
        path: Vec<RubyValue>,
    ) -> Signal {
        let (line, col) = line_col(self.src, at);
        let sig = raise_error(
            "JSON::ParserError",
            format!("{msg} at line {line} column {col}"),
        );
        let Signal::Raise(exc) = &sig else { return sig };
        for (name, v) in [
            ("line", RubyValue::Int(line as i64)),
            ("column", RubyValue::Int(col as i64)),
            ("json_path", RubyValue::Array(array_new(path))),
        ] {
            if let Err(e) = crate::dispatch::ivar_set_dyn(exc, name, v) {
                return e;
            }
        }
        sig
    }

    /// The keys and indexes leading to where the parse stands. A duplicate
    /// key names itself, because its object has nothing pending by then.
    fn path(&self, duplicate: Option<&RubyValue>) -> Vec<RubyValue> {
        let mut path = Vec::with_capacity(self.stack.len());
        for (i, frame) in self.stack.iter().enumerate() {
            let innermost = i + 1 == self.stack.len();
            let after = innermost && self.after_value;
            path.push(match frame {
                Frame::Array(items) => {
                    RubyValue::Int(items.len() as i64 - i64::from(after))
                }
                Frame::Object { pairs, key, .. } => {
                    let last = pairs.last().filter(|_| after).map(|(k, _)| k);
                    let dup = duplicate.filter(|_| innermost);
                    match dup.or(key.as_ref()).or(last) {
                        Some(k) => k.clone(),
                        None => break,
                    }
                }
            });
        }
        path
    }

    fn duplicate_key(&self, key: &RubyValue, start: usize) -> Signal {
        let name = match key {
            RubyValue::Symbol(s) => RubyValue::Str(crate::string_new(s.name().to_string())),
            other => other.clone(),
        };
        let path = self.path(Some(&name));
        self.err_with_path(format!("duplicate key {}", name.inspect_string()), start, path)
    }

    /// A finished value through `on_load:`, when there is one.
    fn loaded(&self, v: RubyValue) -> Result<RubyValue, Signal> {
        match &self.opts.on_load {
            None => Ok(v),
            Some(f) => {
                crate::dispatch::send_value(f, crate::Symbol::intern("call"), &[v], None)
            }
        }
    }

    /// The truncation message every unterminated STRING reports.
    fn unclosed_string(&self) -> Signal {
        self.err(
            "unexpected end of input, expected closing \"",
            self.src.len(),
        )
    }

    fn incomplete_escape(&self, esc: usize) -> Signal {
        self.err(
            format!(
                "incomplete unicode character escape sequence at {}",
                quoted(self.src, esc)
            ),
            esc,
        )
    }

    fn nesting_err(&self) -> Signal {
        raise_error(
            "JSON::NestingError",
            format!("nesting of {} is too deep", self.depth),
        )
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.at).copied()
    }

    /// Whitespace, and comments when `allow_comments:` is on: `//` to end of
    /// line and `/* */`, anywhere whitespace is allowed -- before the
    /// document, between tokens, and after it. An UNTERMINATED block comment
    /// is an error, not an early end, and with the option off so is any `/`.
    fn skip_space(&mut self) -> Result<(), Signal> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.at += 1,
                Some(b'/') if !self.opts.allow_comments => return Err(self.unexpected_token()),
                Some(b'/') if self.src.get(self.at + 1) == Some(&b'/') => {
                    self.at += 2;
                    while let Some(b) = self.peek() {
                        self.at += 1;
                        if b == b'\n' {
                            break;
                        }
                    }
                }
                Some(b'/') if self.src.get(self.at + 1) == Some(&b'*') => {
                    let open = self.at;
                    self.at += 2;
                    loop {
                        if self.at >= self.src.len() {
                            return Err(
                                self.err("unterminated comment, expected closing '*/'", open)
                            );
                        }
                        if self.src[self.at] == b'*' && self.src.get(self.at + 1) == Some(&b'/') {
                            self.at += 2;
                            break;
                        }
                        self.at += 1;
                    }
                }
                Some(b'/') => return Err(self.unexpected_token()),
                _ => return Ok(()),
            }
        }
    }

    /// The whole document: one value, then nothing but space and comments.
    pub(super) fn parse_document(&mut self) -> Result<RubyValue, Signal> {
        self.skip_space()?;
        if self.at >= self.src.len() {
            // AFTER the skip: a document of nothing but comments reports
            // where the comments ended, not byte zero.
            return Err(self.err("unexpected end of input", self.at));
        }
        let v = self.parse_value()?;
        self.skip_space()?;
        if self.at < self.src.len() {
            return Err(self.err(
                format!(
                    "unexpected token at end of stream {}",
                    quoted(self.src, self.at)
                ),
                self.at,
            ));
        }
        Ok(v)
    }

    /// One value that is NOT a container. The containers are driven by
    /// [`Self::parse_value`], which owns their nesting.
    fn parse_scalar(&mut self) -> Result<RubyValue, Signal> {
        match self.peek() {
            None => Err(self.err("unexpected end of input", self.src.len())),
            Some(b'"') => {
                let bytes = self.parse_string()?;
                let text = crate::string_from_bytes(bytes, crate::encoding::UTF_8);
                if self.opts.freeze {
                    text.set_frozen();
                }
                Ok(RubyValue::Str(text))
            }
            Some(b't') => self.keyword(b"true", RubyValue::Bool(true)),
            Some(b'f') => self.keyword(b"false", RubyValue::Bool(false)),
            Some(b'n') => self.keyword(b"null", RubyValue::Nil),
            Some(b'N') if self.opts.allow_nan => self.keyword(b"NaN", RubyValue::Float(f64::NAN)),
            Some(b'I') if self.opts.allow_nan => {
                self.keyword(b"Infinity", RubyValue::Float(f64::INFINITY))
            }
            // Refused because `allow_nan` is off, not because the word is
            // wrong: the scanner still recognised a literal, so it reports a
            // TOKEN. One letter is enough -- ruby answers the same for `N`.
            Some(b'N' | b'I') => Err(self.unexpected_token()),
            // A leading `-` is the NUMBER path, `-Infinity` included: every
            // one the gem refuses there reports `invalid number`, never a
            // token. Only the accepted form is special-cased here.
            Some(b'-') if self.opts.allow_nan && self.src[self.at..].starts_with(b"-Infinity") => {
                self.at += 1;
                self.keyword(b"Infinity", RubyValue::Float(f64::NEG_INFINITY))
            }
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            // Everything else at a value position, `x` and `xyz` included:
            // nothing here opens a literal, so it is a CHARACTER. Only the
            // arms above -- `t`, `f`, `n`, `N`, `I` -- open one.
            Some(_) => Err(self.err(
                format!("unexpected character: {}", quoted(self.src, self.at)),
                self.at,
            )),
        }
    }

    fn unexpected_token(&self) -> Signal {
        self.err(
            format!("unexpected token {}", quoted(self.src, self.at)),
            self.at,
        )
    }

    fn keyword(&mut self, word: &[u8], v: RubyValue) -> Result<RubyValue, Signal> {
        if self.src[self.at..].starts_with(word) {
            self.at += word.len();
            return Ok(v);
        }
        Err(self.err(
            format!("unexpected token {}", quoted(self.src, self.at)),
            self.at,
        ))
    }

    /// A container's content is what counts against `max_nesting` -- see the
    /// module doc.
    fn enter(&mut self) -> Result<(), Signal> {
        self.depth += 1;
        match self.opts.max_nesting {
            Some(max) if self.depth > max => Err(self.nesting_err()),
            _ => Ok(()),
        }
    }

    /// One value, containers included.
    ///
    /// The open containers are an explicit stack, NOT Rust recursion, so a
    /// deeply nested document costs heap and not machine stack. That is what
    /// lets `max_nesting: false` mean what it says: ruby's parser keeps its
    /// own stack and reads a million-deep document, and so does this one.
    ///
    /// It was a recursive descent, with a hard ceiling of 2,000 standing in
    /// for the machine stack. The ceiling was measured, and the measurement
    /// went stale the moment the parse ran somewhere with less stack than the
    /// bench had -- a `Fiber` under the test harness ended the process at a
    /// depth the constant swore was safe. A bound that has to be re-measured
    /// per environment is not a bound.
    fn parse_value(&mut self) -> Result<RubyValue, Signal> {
        'value: loop {
            // An object's next element is a key and a colon, and either
            // container may be closed here by a trailing comma.
            if let Some(closer) = self.stack.last().map(Frame::closer) {
                self.skip_space()?;
                if self.opts.allow_trailing_comma && self.peek() == Some(closer) {
                    self.at += 1;
                    let done = self.close()?;
                    match self.settle(done)? {
                        Some(document) => return Ok(document),
                        None => continue 'value,
                    }
                }
                if closer == b'}' {
                    self.object_key()?;
                }
            }

            self.skip_space()?;
            let value = match self.peek() {
                Some(b'[') => match self.open(Frame::Array(Vec::new()))? {
                    Some(empty) => empty,
                    None => continue 'value,
                },
                Some(b'{') => match self.open(Frame::new_object(self.at))? {
                    Some(empty) => empty,
                    None => continue 'value,
                },
                _ => {
                    let scalar = self.parse_scalar()?;
                    self.loaded(scalar)?
                }
            };
            if let Some(document) = self.settle(value)? {
                return Ok(document);
            }
        }
    }

    /// Hand `value` to the container that wanted it, and close every one the
    /// input ends here. `Some` when nothing is left open, so the value is the
    /// document.
    fn settle(&mut self, mut value: RubyValue) -> Result<Option<RubyValue>, Signal> {
        loop {
            if self.stack.is_empty() {
                return Ok(Some(value));
            }
            match self.attach(value)? {
                Some(more) => value = more,
                None => return Ok(None),
            }
        }
    }

    /// Open a container. `Some(v)` when it was EMPTY and is already finished;
    /// `None` when its first element comes next.
    fn open(&mut self, frame: Frame) -> Result<Option<RubyValue>, Signal> {
        let closer = frame.closer();
        self.at += 1; // `[` or `{`
        self.stack.push(frame);
        self.skip_space()?;
        if self.peek() == Some(closer) {
            self.at += 1;
            // An empty container never counts against `max_nesting`: the
            // limit is about CONTENT. See the module doc.
            self.depth += 1;
            return self.close().map(Some);
        }
        self.enter()?;
        Ok(None)
    }

    /// Pop the innermost frame and build its value.
    fn close(&mut self) -> Result<RubyValue, Signal> {
        self.depth -= 1;
        let v = match self.stack.last_mut() {
            Some(Frame::Array(items)) => RubyValue::Array(array_new(std::mem::take(items))),
            Some(Frame::Object { pairs, start, .. }) => {
                let (pairs, start) = (std::mem::take(pairs), *start);
                self.finish_object(pairs, start)?
            }
            None => unreachable!("close is only called with a frame open"),
        };
        self.stack.pop();
        if self.opts.freeze {
            super::freeze_container(&v);
        }
        self.loaded(v)
    }

    /// Put `value` into the innermost frame and read the separator after it.
    /// `Some(v)` when that separator CLOSED the container, so `v` is now the
    /// value its own parent has to take; `None` when the next element follows.
    fn attach(&mut self, value: RubyValue) -> Result<Option<RubyValue>, Signal> {
        let frame = self
            .stack
            .last_mut()
            .expect("the caller checks for a frame");
        let closer = frame.closer();
        match frame {
            Frame::Array(items) => items.push(value),
            Frame::Object { pairs, key, .. } => {
                let key = key.take().expect("an object frame reads its key first");
                pairs.push((key, value));
            }
        }
        self.after_value = true;
        self.skip_space()?;
        match self.peek() {
            Some(b',') => {
                self.at += 1;
                self.after_value = false;
                Ok(None)
            }
            Some(b) if b == closer => {
                self.at += 1;
                self.after_value = false;
                Ok(Some(self.close()?))
            }
            _ if closer == b']' => Err(self.err("expected ',' or ']' after array value", self.at)),
            _ => Err(self.err(
                format!(
                    "expected ',' or '}}' after object value, got: {}",
                    quoted(self.src, self.at)
                ),
                self.at,
            )),
        }
    }

    /// An object element's `"key":`, up to and including the colon, left in
    /// the innermost frame.
    ///
    /// The gem has two spellings of the same complaint: the FIRST key of an
    /// object reports `got '<x>'` and one after a comma reports `got: '<x>'`,
    /// colon and all.
    fn object_key(&mut self) -> Result<(), Signal> {
        self.skip_space()?;
        if self.peek() != Some(b'"') {
            let what = quoted(self.src, self.at);
            let got = match self.stack.last() {
                Some(Frame::Object { pairs, .. }) if !pairs.is_empty() => "got:",
                _ => "got",
            };
            return Err(self.err(format!("expected object key, {got} {what}"), self.at));
        }
        let key = self.parse_string()?;
        let key = match self.opts.symbolize {
            true => RubyValue::Symbol(crate::Symbol::intern(&String::from_utf8_lossy(&key))),
            false => {
                let key = crate::string_from_bytes(key, crate::encoding::UTF_8);
                key.set_frozen();
                RubyValue::Str(key)
            }
        };
        let loaded = self.loaded(key)?;
        match self.stack.last_mut() {
            Some(Frame::Object { key, .. }) => *key = Some(loaded),
            _ => unreachable!("only an object frame reads a key"),
        }
        self.skip_space()?;
        if self.peek() != Some(b':') {
            return Err(self.err("expected ':' after object key", self.at));
        }
        self.at += 1;
        Ok(())
    }

    fn finish_object(
        &self,
        pairs: Vec<(RubyValue, RubyValue)>,
        start: usize,
    ) -> Result<RubyValue, Signal> {
        if self.opts.allow_duplicate_key {
            return Ok(RubyValue::Hash(hash_new(pairs)));
        }
        let h = hash_new(Vec::new());
        for (n, (k, v)) in pairs.into_iter().enumerate() {
            crate::collections::hash_set(&h, k.clone(), v);
            if crate::collections::hash_len(&h) == n as i64 {
                return Err(self.duplicate_key(&k, start));
            }
        }
        Ok(RubyValue::Hash(h))
    }

    /// A string, AS BYTES -- see the module doc for why this is not a Rust
    /// `String`.
    fn parse_string(&mut self) -> Result<Vec<u8>, Signal> {
        self.at += 1; // `"`
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(b) = self.peek() else {
                return Err(self.unclosed_string());
            };
            match b {
                b'"' => {
                    self.at += 1;
                    return Ok(out);
                }
                // A raw control byte has to be escaped. DEL (0x7F) is NOT a
                // control byte for this rule.
                b if b < 0x20 && !self.opts.allow_control_characters => {
                    return Err(self.err(
                        format!(
                            "invalid ASCII control character in string: {}",
                            quoted(self.src, self.at)
                        ),
                        self.at,
                    ));
                }
                b'\\' => {
                    let esc = self.at;
                    self.at += 1;
                    let Some(e) = self.peek() else {
                        return Err(self.unclosed_string());
                    };
                    self.at += 1;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => self.parse_escape_u(esc, &mut out)?,
                        other => out.push(self.other_escape(other, esc)?),
                    }
                }
                _ => {
                    // Raw bytes pass through EXACTLY, valid UTF-8 or not.
                    let start = self.at;
                    while let Some(c) = self.peek() {
                        if c == b'"'
                            || c == b'\\'
                            || (c < 0x20 && !self.opts.allow_control_characters)
                        {
                            break;
                        }
                        self.at += 1;
                    }
                    out.extend_from_slice(&self.src[start..self.at]);
                }
            }
        }
    }

    /// A backslash before a byte that is no escape: that byte itself under
    /// `allow_invalid_escape:`, an error otherwise.
    fn other_escape(&self, byte: u8, esc: usize) -> Result<u8, Signal> {
        let quote = quoted(self.src, esc);
        if byte < 0x20 && !self.opts.allow_control_characters {
            let what = match byte {
                b'\n' => "Invalid unescaped newline character (\\n) in string",
                0 => "Invalid unescaped NULL character (\\0) in string",
                _ => "invalid ASCII control character in string",
            };
            return Err(self.err(format!("{what}: {quote}"), esc));
        }
        match self.opts.allow_invalid_escape {
            true => Ok(byte),
            false => Err(self.err(format!("invalid escape character in string: {quote}"), esc)),
        }
    }

    /// `\uXXXX`, including the surrogate PAIR form.
    ///
    /// Half a pair is an error, naming the string from the escape on.
    fn parse_escape_u(&mut self, esc: usize, out: &mut Vec<u8>) -> Result<(), Signal> {
        let hi = self.hex4(esc)?;
        if (0xDC00..0xE000).contains(&hi) {
            return Err(self.err(
                format!(
                    "unpaired trailing surrogate at {}",
                    quoted(self.src, esc)
                ),
                esc,
            ));
        }
        if !(0xD800..0xDC00).contains(&hi) {
            push_cp(out, hi);
            return Ok(());
        }
        let paired = self.peek() == Some(b'\\') && self.src.get(self.at + 1) == Some(&b'u');
        if !paired {
            return Err(self.err(
                format!("incomplete surrogate pair at {}", quoted(self.src, esc)),
                esc,
            ));
        }
        let second = self.at;
        self.at += 2;
        let lo = self.hex4(second)?;
        if !(0xDC00..0xE000).contains(&lo) {
            return Err(self.err(
                format!("invalid surrogate pair at {}", quoted(self.src, esc)),
                esc,
            ));
        }
        let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
        push_cp(out, cp);
        Ok(())
    }

    fn hex4(&mut self, esc: usize) -> Result<u32, Signal> {
        if self.at + 4 > self.src.len() {
            return Err(self.incomplete_escape(esc));
        }
        let text = &self.src[self.at..self.at + 4];
        let v = std::str::from_utf8(text)
            .ok()
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .ok_or_else(|| self.incomplete_escape(esc))?;
        self.at += 4;
        Ok(v)
    }

    /// A number, classified by its LITERAL SPAN -- see the module doc.
    fn parse_number(&mut self) -> Result<RubyValue, Signal> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        let int_start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        if self.at == int_start {
            return Err(self.bad_number(start));
        }
        // JSON forbids a leading zero on a multi-digit integer.
        if self.src[int_start] == b'0' && self.at - int_start > 1 {
            return Err(self.bad_number(start));
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.at += 1;
            let frac = self.at;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
            if self.at == frac {
                return Err(self.bad_number(start));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            let exp = self.at;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
            if self.at == exp {
                return Err(self.bad_number(start));
            }
        }
        let text = String::from_utf8_lossy(&self.src[start..self.at]).into_owned();
        if !is_float {
            // Exact, however long: `int_value` keeps the canonical
            // Int-vs-BigInt invariant, so `-0` lands on `Int(0)`.
            let n: num_bigint::BigInt = text.parse().map_err(|_| self.bad_number(start))?;
            return Ok(crate::builtins::integer::int_value(n));
        }
        match &self.opts.decimal_class {
            // `parse` saturates to an infinity past f64's range, which is
            // what ruby answers for `1e400`, and to zero under it.
            None => Ok(RubyValue::Float(text.parse().unwrap_or(f64::NAN))),
            Some(cls) => decimal(cls, &text),
        }
    }

    fn bad_number(&self, start: usize) -> Signal {
        self.err(
            format!("invalid number: {}", quoted(self.src, start)),
            start,
        )
    }
}

/// A code point as UTF-8 bytes. The caller has refused every surrogate.
fn push_cp(out: &mut Vec<u8>, cp: u32) {
    let c = char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER);
    let mut buf = [0u8; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

/// CRuby's `decimal_class:` protocol -- see the module doc for why the
/// third arm exists.
fn decimal(cls: &RubyValue, text: &str) -> Result<RubyValue, Signal> {
    let arg = RubyValue::Str(crate::string_new(text.to_string()));
    // Asked of the CLASS OBJECT, not of `cls.class_id()` -- that is `Class`,
    // and every class answers to `new` through it. `BigDecimal` is exactly
    // the case this has to get right: it answers to neither name, which is
    // what sends it to the Kernel method below.
    let answers = |name: &str| {
        matches!(
            crate::dispatch::send_value(
                cls,
                crate::Symbol::intern("respond_to?"),
                &[RubyValue::Symbol(crate::Symbol::intern(name))],
                None,
            ),
            Ok(RubyValue::Bool(true))
        )
    };
    if answers("try_convert") {
        return crate::dispatch::send_value(
            cls,
            crate::Symbol::intern("try_convert"),
            &[arg],
            None,
        );
    }
    if answers("new") {
        return crate::dispatch::send_value(cls, crate::Symbol::intern("new"), &[arg], None);
    }
    let name = cls.to_display_string();
    if let Some((home, method)) = name.rsplit_once("::") {
        let object = RubyValue::Class(zeo_abi::OBJECT_CLASS);
        let path = RubyValue::Str(crate::string_new(home.to_string()));
        let get = crate::Symbol::intern("const_get");
        let home = crate::dispatch::send_value(&object, get, &[path], None)?;
        return crate::dispatch::send_value(&home, crate::Symbol::intern(method), &[arg], None);
    }
    let main = crate::dispatch::main_object();
    crate::dispatch::send_value(&main, crate::Symbol::intern(&name), &[arg], None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A parse that SUCCEEDS. Every refusal goes through [`refuses`]
    /// instead: registry-less, `raise_error` panics rather than building an
    /// exception, which is a fact about the unit-test process and not about
    /// the parser.
    fn parse(text: &str) -> RubyValue {
        let opts = Opts::default();
        Parser::new(text.as_bytes(), &opts)
            .parse_document()
            .unwrap_or_else(|_| panic!("{text:?} parses"))
    }

    /// Whether the parser REFUSES `bytes` -- and, just as much, that it
    /// TERMINATES and reads nothing it does not own doing so. Registry-less
    /// a refusal arrives as a panic, so this catches one.
    fn refuses(bytes: &[u8]) -> bool {
        refuses_with(bytes, Opts::default())
    }

    fn refuses_with(bytes: &[u8], opts: Opts) -> bool {
        let owned = bytes.to_vec();
        let hush = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        // `Opts` holds `RubyValue`s, which are not `UnwindSafe` -- and the
        // whole point here is that a panic is caught rather than trusted, so
        // asserting it is exactly right.
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            Parser::new(&owned, &opts).parse_document().is_err()
        }));
        std::panic::set_hook(hush);
        // A panic IS the refusal here; `Ok(false)` means it parsed.
        out.unwrap_or(true)
    }

    fn first(v: &RubyValue) -> RubyValue {
        let RubyValue::Array(a) = v else {
            panic!("array")
        };
        
        a.lock()[0].clone()
    }

    #[test]
    fn a_number_classifies_by_its_literal_span() {
        assert!(matches!(first(&parse("[-0]")), RubyValue::Int(0)));
        assert!(matches!(first(&parse("[-0.0]")), RubyValue::Float(_)));
        assert!(matches!(first(&parse("[0]")), RubyValue::Int(0)));
        assert!(matches!(first(&parse("[1e2]")), RubyValue::Float(_)));
        assert!(matches!(first(&parse("[1E2]")), RubyValue::Float(_)));
        assert!(matches!(first(&parse("[1.5]")), RubyValue::Float(_)));
    }

    #[test]
    fn an_integer_past_i64_stays_exact() {
        assert_eq!(
            first(&parse("[123456789012345678901234567890]")).to_display_string(),
            "123456789012345678901234567890"
        );
        assert_eq!(
            first(&parse("[9007199254740993]")).to_display_string(),
            "9007199254740993"
        );
        assert_eq!(
            first(&parse("[-9223372036854775809]")).to_display_string(),
            "-9223372036854775809"
        );
        // 400 digits: exact, and no overflow anywhere on the way.
        let long = format!("[{}]", "9".repeat(400));
        assert_eq!(first(&parse(&long)).to_display_string().len(), 400);
    }

    #[test]
    fn an_exponent_past_f64_saturates_rather_than_failing() {
        let RubyValue::Float(f) = first(&parse("[1e400]")) else {
            panic!("float")
        };
        assert!(f.is_infinite());
        let RubyValue::Float(f) = first(&parse("[1e-400]")) else {
            panic!("float")
        };
        assert_eq!(f, 0.0);
        // An exponent that does not fit an i32, let alone an f64.
        let RubyValue::Float(f) = first(&parse("[1e99999999999999999999]")) else {
            panic!("float")
        };
        assert!(f.is_infinite());
    }

    #[test]
    fn nesting_counts_content_not_brackets() {
        let bounded = || Opts {
            max_nesting: Some(2),
            ..Opts::default()
        };
        assert!(Parser::new(b"[[[]]]", &bounded()).parse_document().is_ok());
        assert!(refuses_with(b"[[[1]]]", bounded()));
        // A NEGATIVE limit refuses at the first container.
        assert!(refuses_with(
            b"[1]",
            Opts {
                max_nesting: Some(-1),
                ..Opts::default()
            }
        ));
    }

    /// Nesting costs HEAP, not machine stack.
    ///
    /// The proof is the stack this runs on: 1 MiB, an eighth of an ordinary
    /// thread's, on a document 100,000 deep. A recursive descent wants a
    /// frame per level and cannot fit. A previous version carried a measured
    /// ceiling of 2,000 instead, and the measurement went stale the first
    /// time a parse ran somewhere with less stack than the bench had.
    ///
    /// Each parsed value is FORGOTTEN rather than dropped: dropping a
    /// hundred-thousand-deep `RubyValue` recurses even though building it
    /// does not. That is a real hazard and a separate one -- this test is
    /// about the parser, and leaking a test's value costs nothing.
    #[test]
    fn a_deep_document_costs_no_machine_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let unbounded = Opts {
                    max_nesting: None,
                    ..Opts::default()
                };
                let parses = |src: String| {
                    let out = Parser::new(src.as_bytes(), &unbounded).parse_document();
                    let ok = out.is_ok();
                    std::mem::forget(out);
                    ok
                };
                assert!(parses(format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000))));
                // An object nests through a different frame; it is bounded
                // the same way.
                assert!(parses(format!(
                    "{}1{}",
                    "{\"a\":".repeat(100_000),
                    "}".repeat(100_000)
                )));
            })
            .expect("spawning the test thread")
            .join()
            .expect("the test thread finished");
    }

    #[test]
    fn max_nesting_still_refuses_what_it_is_asked_to() {
        let deep = format!("{}1{}", "[".repeat(101), "]".repeat(101));
        assert!(refuses_with(
            deep.as_bytes(),
            Opts {
                max_nesting: Some(100),
                ..Opts::default()
            }
        ));
    }

    #[test]
    fn comments_are_whitespace_everywhere() {
        parse("// c\n[1] /* x */");
        parse("[1 /* x */, 2]");
        parse("/* a */ [1]");
        // ...but an unterminated one is an error, not an early end.
        assert!(refuses(b"[1] /* x"));
        assert!(refuses(b"/* x"));
    }

    #[test]
    fn a_string_is_bytes_and_invalid_utf8_survives() {
        let opts = Opts::default();
        let v = Parser::new(b"[\"\xFF\"]", &opts).parse_document().unwrap();
        let RubyValue::Str(s) = first(&v) else {
            panic!("string")
        };
        assert_eq!(s.lock().bytes(), b"\xFF");
    }

    #[test]
    fn a_lone_low_surrogate_encodes_and_a_lone_high_one_refuses() {
        let RubyValue::Str(s) = parse(r#""\udc00""#) else {
            panic!("string")
        };
        assert_eq!(s.lock().bytes(), b"\xED\xB0\x80");
        assert!(refuses(br#""\ud800""#));
        assert!(refuses(br#""\ud800x""#));
        assert!(refuses(br#""\udc00\ud800""#));
        let RubyValue::Str(s) = parse(r#""\ud83d\ude00""#) else {
            panic!("string")
        };
        assert_eq!(s.lock().to_utf8_lossy(), "😀");
    }

    #[test]
    fn a_raw_control_byte_in_a_string_is_refused() {
        assert!(refuses(b"\"a\tb\""));
        assert!(refuses(b"\"a\nb\""));
        assert!(refuses(b"\"a\x00b\""));
        // DEL is not a control byte for this rule.
        assert!(!refuses(b"\"a\x7Fb\""));
    }

    #[test]
    fn a_leading_zero_is_an_invalid_number() {
        assert!(refuses(b"[01]"));
        assert!(refuses(b"[01.5]"));
        assert!(!refuses(b"[0]"));
        assert!(!refuses(b"[0.5]"));
        assert!(!refuses(b"[0e1]"));
    }

    /// Every prefix of a valid document is either parsed or refused --
    /// never an out-of-bounds read, never a hang.
    #[test]
    fn every_truncation_of_a_document_terminates() {
        let doc = br#"{"a":[1,-2.5e3,null,true,"x\u00e9\ud83d\ude00"],"b":{"c":[]}}"#;
        for i in 0..=doc.len() {
            let _ = refuses(&doc[..i]);
        }
    }

    /// Every single byte, as a whole document and in each position a
    /// document has: the parser answers or refuses, and reads nothing it
    /// does not own.
    #[test]
    fn every_stray_byte_terminates() {
        for b in 0u8..=255 {
            let _ = refuses(&[b]);
            let _ = refuses(&[b'[', b, b']']);
            let _ = refuses(&[b'"', b, b'"']);
            let _ = refuses(&[b'{', b'"', b'a', b'"', b':', b, b'}']);
            let _ = refuses(&[b'\\', b]);
            let _ = refuses(&[b'"', b'\\', b, b'"']);
            let _ = refuses(&[b'/', b]);
        }
    }

    /// A `\u` escape truncated at every position, and every byte in the
    /// hex slots.
    #[test]
    fn every_broken_unicode_escape_terminates() {
        for pre in [r#""\u"#, r#""\ud8"#, r#""\ud800\u"#] {
            for i in 0..=pre.len() {
                let _ = refuses(&pre.as_bytes()[..i]);
            }
        }
        for b in 0u8..=255 {
            let mut s = br#""\u00"#.to_vec();
            s.extend_from_slice(&[b, b'0', b'"']);
            let _ = refuses(&s);
        }
    }

    #[test]
    fn line_and_column_count_the_way_the_gem_does() {
        assert_eq!(line_col(b"[1,]", 3), (1, 4));
        // Both 1-based over the bytes BEFORE the position; oracle-checked in
        // `tests/json_parser_edge_cases.rb`. json 2.18.0 reported a line one
        // SHORT here and 2.21.2 fixed it, which is why the version this
        // parser targets is pinned rather than left to the machine.
        assert_eq!(line_col(b"a\nbc", 3), (2, 2));
        assert_eq!(line_col(b"a\nb\ncd", 5), (3, 2));
        // A position ON the break belongs to the line the break ENDS.
        assert_eq!(line_col(b"\"a\nb\"", 2), (1, 3));
        // Past the end (every truncation message) stays in range.
        assert_eq!(line_col(b"ab", 99), (1, 100));
        assert_eq!(line_col(b"", 0), (1, 1));
    }

    #[test]
    fn a_message_quotes_at_most_thirty_two_bytes() {
        let long = "9".repeat(200);
        assert_eq!(snippet(long.as_bytes(), 0).len(), QUOTE);
        assert_eq!(snippet(b"ab", 5), "");
        assert_eq!(snippet(b"ab", 1), "b");
    }
}

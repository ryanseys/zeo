//! A double as `%f`, `%e`, `%g` and `%a` write it.
//!
//! Ruby carries its own `vfprintf` (vsnprintf.c) and its own `dtoa`
//! (missing/dtoa.c), and the pair answers differently from both C and Rust.
//! `dtoa` first tries plain floating-point arithmetic. When the part it is
//! about to drop is within that arithmetic's error of one half, ruby's copy
//! calls the value a tie and rounds to even, where the original starts again
//! with exact integers. 2.675 is really 2.67499999999999982, so C prints
//! "2.67" for `%.2f`; the quick path sees 2.675 and ruby prints "2.68". The
//! quick path is therefore part of the answer, not only a fast way to it, and
//! [`Digits::quick`] repeats its arithmetic operation for operation.

use std::io::Write;

/// How many digits a conversion asks for.
#[derive(Clone, Copy)]
enum Request {
    /// So many significant digits, at least one (`dtoa` mode 2).
    Significant(usize),
    /// So many digits after the decimal point (`dtoa` mode 3).
    Places(usize),
}

/// The decimal digits of a value: `0.d1d2d3... x 10^point`.
#[derive(Default)]
struct Digits {
    buf: Vec<u8>,
    point: i32,
}

/// What the quick path could settle.
enum Quick {
    /// The digits are right as they stand.
    Done,
    /// Within rounding error of a tie whose last kept digit is even: the
    /// digits are kept, and only their trailing zeros are in question.
    EvenTie,
    /// Too many digits, or too close to call.
    Failed,
}

/// `Quick_max`: past this many digits a double's own arithmetic is not enough.
const QUICK_MAX: i32 = 14;

/// More digits than any double has, on either side of the point. What is asked
/// for past this is zeros.
const MOST_DIGITS: usize = 1100;

const TENS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];
const BIG_TENS: [f64; 5] = [1e16, 1e32, 1e64, 1e128, 1e256];

/// `dtoa`'s estimate of `floor(log10(value))`, which may be one too large, and
/// whether it still has to be checked.
fn estimate_exponent(value: f64) -> (i32, bool) {
    const FRACTION: u64 = (1 << 52) - 1;
    const ONE: u64 = 1023 << 52;
    #[expect(
        clippy::approx_constant,
        reason = "dtoa's own constant, short of the nearest double, decides the estimate"
    )]
    const LOG10_2: f64 = 0.301029995663981;
    let bits = value.to_bits();
    let biased = (bits >> 52) as i32;
    let (scaled, exponent) = if biased != 0 {
        (f64::from_bits(bits & FRACTION | ONE), biased - 1023)
    } else {
        // Denormal: its top 32 bits, read as 1.x.
        let length = 64 - bits.leading_zeros() as i32;
        let top = if length > 32 {
            (bits >> (length - 32)) as u32
        } else {
            (bits as u32) << (32 - length)
        };
        (f64::from(top) / 2_147_483_648.0, length - 1075)
    };
    let log = (scaled - 1.5) * 0.289529654602168 + 0.1760912590558 + f64::from(exponent) * LOG10_2;
    let k = log.floor() as i32;
    match TENS.get(k as usize) {
        Some(ten) if k >= 0 => (k - i32::from(value < *ten), false),
        _ => (k, true),
    }
}

impl Digits {
    /// The digits of a positive finite `value`.
    fn of(value: f64, request: Request) -> Digits {
        let mut digits = Digits::default();
        match digits.quick(value, request) {
            Quick::Done => {}
            Quick::EvenTie => {
                // An integer of up to 15 digits keeps its zeros: `dtoa` divides
                // those exactly and stops without stripping. Any other value
                // strips them unless what it dropped was really over the half.
                let kept = Digits {
                    buf: std::mem::take(&mut digits.buf),
                    point: digits.point,
                };
                if value.fract() != 0.0 || kept.point > 15 {
                    digits.exact(value, request);
                    if digits.point == kept.point && kept.buf.starts_with(&digits.buf) {
                        return digits;
                    }
                }
                return kept;
            }
            Quick::Failed => digits.exact(value, request),
        }
        digits
    }

    fn quick(&mut self, value: f64, request: Request) -> Quick {
        let (mut k, check) = estimate_exponent(value);
        let (mut limit, less) = match request {
            Request::Significant(n) => {
                let n = n.clamp(1, MOST_DIGITS) as i32;
                (n, n)
            }
            Request::Places(n) => {
                let n = n.min(MOST_DIGITS) as i32 + k + 1;
                (n, n - 1)
            }
        };
        if !(1..=QUICK_MAX).contains(&limit) {
            return Quick::Failed;
        }
        let mut d = value;
        let mut steps = 2;
        if k > 0 {
            let mut scale = TENS[(k & 0xf) as usize];
            let mut j = k >> 4;
            if j & 0x10 != 0 {
                j &= 0xf;
                d /= BIG_TENS[4];
                steps += 1;
            }
            for big in BIG_TENS {
                if j == 0 {
                    break;
                }
                if j & 1 != 0 {
                    steps += 1;
                    scale *= big;
                }
                j >>= 1;
            }
            d /= scale;
        } else if k < 0 {
            d *= TENS[(-k & 0xf) as usize];
            let mut j = -k >> 4;
            for big in BIG_TENS {
                if j == 0 {
                    break;
                }
                if j & 1 != 0 {
                    steps += 1;
                    d *= big;
                }
                j >>= 1;
            }
        }
        if check && d < 1.0 {
            if less <= 0 {
                return Quick::Failed;
            }
            limit = less;
            k -= 1;
            d *= 10.0;
            steps += 1;
        }
        // The error so far, in the last place of `d`, carried to the last digit.
        let error = (f64::from(steps) * d + 7.0) * f64::EPSILON * TENS[limit as usize - 1];
        self.point = k + 1;
        let mut i = 1;
        loop {
            let digit = d as i32;
            d -= f64::from(digit);
            if d == 0.0 {
                limit = i;
            }
            self.buf.push(b'0' + digit as u8);
            if i == limit {
                break;
            }
            i += 1;
            d *= 10.0;
        }
        if d > 0.5 + error {
            self.round_up();
            Quick::Done
        } else if d < 0.5 - error {
            self.trim();
            Quick::Done
        } else if digit_is_odd(&self.buf) {
            self.round_up();
            Quick::Done
        } else {
            Quick::EvenTie
        }
    }

    /// Correctly rounded digits, ties to even.
    fn exact(&mut self, value: f64, request: Request) {
        self.buf.clear();
        match request {
            Request::Significant(n) => {
                let decimals = n.clamp(1, MOST_DIGITS) - 1;
                write!(self.buf, "{value:.decimals$e}").expect("a Vec takes any write");
                let e = self
                    .buf
                    .iter()
                    .position(|b| *b == b'e')
                    .expect("{:e} writes an exponent");
                let exponent: i32 = std::str::from_utf8(&self.buf[e + 1..])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .expect("{:e}'s exponent is an integer");
                self.buf.truncate(e);
                self.point = exponent + 1;
                if decimals > 0 {
                    self.buf.remove(1);
                }
            }
            Request::Places(n) => {
                let decimals = n.min(MOST_DIGITS);
                write!(self.buf, "{value:.decimals$}").expect("a Vec takes any write");
                self.point = match self.buf.iter().position(|b| *b == b'.') {
                    Some(dot) => {
                        self.buf.remove(dot);
                        dot as i32
                    }
                    None => self.buf.len() as i32,
                };
                let zeros = self.buf.iter().take_while(|b| **b == b'0').count();
                self.buf.drain(..zeros);
                self.point -= zeros as i32;
            }
        }
        self.trim();
    }

    fn trim(&mut self) {
        while self.buf.last() == Some(&b'0') {
            self.buf.pop();
        }
    }

    fn round_up(&mut self) {
        while self.buf.last() == Some(&b'9') {
            self.buf.pop();
        }
        match self.buf.last_mut() {
            Some(last) => *last += 1,
            None => {
                self.buf.push(b'1');
                self.point += 1;
            }
        }
    }

    /// `BSD__hdtoa`: the value as `0x1.hhh`, always normalized. No `count`
    /// keeps every digit that matters.
    fn hexadecimal(value: f64, count: Option<usize>, upper: bool) -> Digits {
        /// `SIGFIGS`, one more than a double can fill. Asking for 14 digits
        /// therefore still rounds, and loses the last bit.
        const ALL: usize = 15;
        const FRACTION: u64 = (1 << 52) - 1;
        if value == 0.0 {
            return Digits {
                buf: vec![b'0'],
                point: 1,
            };
        }
        let biased = |v: f64| (v.to_bits() >> 52) as i32 & 0x7ff;
        let (mut value, mut point) = match biased(value) {
            0 => {
                let scaled = value * f64::from_bits((514 + 1023) << 52);
                (scaled, biased(scaled) - 514 - 1022)
            }
            e => (value, e - 1022),
        };
        let count = count.map(|n| n.max(1));
        if let Some(n) = count
            && n < ALL
        {
            // Adding 1.0 to a number of the right size drops exactly the
            // digits that are not wanted, and rounds.
            let offset = 4 * n as i32 + 1024 - 4 - 53;
            value = f64::from_bits(value.to_bits() & FRACTION | (offset as u64) << 52);
            value = value + 1.0 - 1.0;
            point += biased(value) - offset;
        }
        let table: &[u8; 16] = match upper {
            true => b"0123456789ABCDEF",
            false => b"0123456789abcdef",
        };
        let fraction = value.to_bits() & FRACTION;
        let mut buf = vec![b'1'];
        buf.extend((0..13).map(|i| table[(fraction >> (48 - 4 * i)) as usize & 0xf]));
        match count {
            Some(n) => buf.truncate(n),
            None => {
                while buf.last() == Some(&b'0') {
                    buf.pop();
                }
            }
        }
        Digits { buf, point }
    }

    /// Zeros up to `count` digits, for a conversion that shows them.
    fn pad(&mut self, count: usize) {
        if self.buf.len() < count {
            self.buf.resize(count, b'0');
        }
    }
}

fn digit_is_odd(digits: &[u8]) -> bool {
    digits.last().is_some_and(|d| d & 1 == 1)
}

fn zeros(out: &mut Vec<u8>, count: usize) {
    out.resize(out.len() + count, b'0');
}

/// `d.ddde+XX`, the point there when a digit follows it or `alt` asks for it.
fn exponential(out: &mut Vec<u8>, digits: &Digits, alt: bool, letter: u8) {
    out.push(digits.buf[0]);
    if digits.buf.len() > 1 || alt {
        out.push(b'.');
        out.extend_from_slice(&digits.buf[1..]);
    }
    let exponent = digits.point - 1;
    let sign = if exponent < 0 { '-' } else { '+' };
    let least = if letter & 15 == 0 { 1 } else { 2 };
    write!(
        out,
        "{}{sign}{:0least$}",
        letter as char,
        exponent.unsigned_abs()
    )
    .expect("a Vec takes any write");
}

/// Appends finite `value` without its sign or its `0x`. `alt` is the `#` flag.
pub(super) fn write_float(
    out: &mut Vec<u8>,
    value: f64,
    conversion: u8,
    precision: Option<usize>,
    alt: bool,
) {
    let value = value.abs();
    match conversion {
        b'f' => {
            let places = precision.unwrap_or(6);
            let digits = match value {
                0.0 => Digits::default(),
                _ => Digits::of(value, Request::Places(places)),
            };
            let (buf, point) = (&digits.buf, digits.point);
            let whole = point.max(0) as usize;
            if whole == 0 {
                out.push(b'0');
            } else {
                let shown = whole.min(buf.len());
                out.extend_from_slice(&buf[..shown]);
                zeros(out, whole - shown);
            }
            if places > 0 || alt {
                out.push(b'.');
            }
            let end = out.len() + places;
            if !buf.is_empty() {
                zeros(out, point.min(0).unsigned_abs() as usize);
                out.extend_from_slice(&buf[whole.min(buf.len())..]);
            }
            out.resize(end, b'0');
        }
        b'e' | b'E' => {
            let places = precision.unwrap_or(6);
            let mut digits = significant(value, places + 1);
            digits.pad(places + 1);
            exponential(out, &digits, alt, conversion);
        }
        b'g' | b'G' => {
            let count = precision.unwrap_or(6);
            let mut digits = significant(value, count);
            if alt {
                digits.pad(count);
            }
            let point = digits.point;
            if point <= -4 || (point > 1 && point as usize > count) {
                exponential(out, &digits, alt, conversion - 2);
                return;
            }
            let buf = &digits.buf;
            if value == 0.0 {
                out.push(b'0');
                if alt {
                    out.push(b'.');
                    zeros(out, count.saturating_sub(1));
                }
            } else if point <= 0 {
                out.extend_from_slice(b"0.");
                zeros(out, point.unsigned_abs() as usize);
                out.extend_from_slice(buf);
            } else if point as usize >= buf.len() {
                out.extend_from_slice(buf);
                zeros(out, point as usize - buf.len());
                if alt {
                    out.push(b'.');
                }
            } else {
                let (whole, decimals) = buf.split_at(point as usize);
                out.extend_from_slice(whole);
                out.push(b'.');
                out.extend_from_slice(decimals);
            }
        }
        _ => {
            let count = precision.map(|p| p + 1);
            let mut digits = Digits::hexadecimal(value, count, conversion == b'A');
            digits.pad(count.unwrap_or(0));
            exponential(out, &digits, alt, conversion + (b'p' - b'a'));
        }
    }
}

fn significant(value: f64, count: usize) -> Digits {
    match value {
        0.0 => Digits {
            buf: vec![b'0'],
            point: 1,
        },
        _ => Digits::of(value, Request::Significant(count)),
    }
}

#[cfg(test)]
mod tests {
    use super::write_float;

    fn text(value: f64, conversion: u8, precision: Option<usize>, alt: bool) -> String {
        let mut out = Vec::new();
        write_float(&mut out, value, conversion, precision, alt);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_near_tie_rounds_to_even() {
        assert_eq!(text(2.675, b'f', Some(2), false), "2.68");
        assert_eq!(text(2.345, b'f', Some(2), false), "2.34");
        assert_eq!(text(1.15, b'f', Some(1), false), "1.2");
        assert_eq!(text(0.5, b'f', Some(0), false), "0");
        assert_eq!(text(1.5, b'f', Some(0), false), "2");
    }

    #[test]
    fn digits_past_the_quick_path_are_exact() {
        assert_eq!(text(0.1, b'f', Some(20), false), "0.10000000000000000555");
        assert_eq!(text(5e-324, b'e', Some(2), false), "4.94e-324");
        assert_eq!(text(1e23, b'f', Some(0), false), "99999999999999991611392");
    }

    #[test]
    fn hexadecimal_floats() {
        assert_eq!(text(1.0, b'a', None, false), "1p+0");
        assert_eq!(text(0.0, b'a', None, false), "0p+0");
        assert_eq!(text(2.5, b'A', Some(2), false), "1.40P+1");
        assert_eq!(text(5e-324, b'a', None, false), "1p-1074");
    }
}

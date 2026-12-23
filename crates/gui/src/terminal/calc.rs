//! The calculator behind lines like `2**10` and `0xff ^ 3`: Python's arithmetic,
//! with whole numbers of any size.

use num_bigint::{BigInt, Sign};
use num_traits::{Num, One, Signed, ToPrimitive, Zero};

const MAX_DIGITS: usize = 10_000;
const MAX_DEPTH: usize = 200;

enum Stop {
    /// Not arithmetic: let it be a command.
    NotMath,
    /// Arithmetic that can't be worked out.
    Error(&'static str),
}
use Stop::{Error, NotMath};

const TOO_LARGE: Stop = Error("Calculation resulted in a number too large to handle.");
const TOO_LONG: Stop = Error("Calculation resulted in an integer too large to handle.");
const DIVISION_BY_ZERO: Stop = Error("Division by zero.");

type Res<T> = Result<T, Stop>;

/// The value as text, None if `text` isn't arithmetic, or why it can't be computed.
pub fn evaluate(text: &str) -> Result<Option<String>, &'static str> {
    let run = || {
        let mut parser = Parser { tokens: tokenize(text)?, at: 0, depth: 0 };
        let value = parser.expression(0)?;
        if parser.at != parser.tokens.len() { Err(NotMath) } else { value.print() }
    };
    match run() {
        Ok(text) => Ok(Some(text)),
        Err(NotMath) => Ok(None),
        Err(Error(why)) => Err(why),
    }
}

#[derive(Clone)]
enum Number {
    Int(BigInt),
    Float(f64),
}
use Number::{Float, Int};

impl Number {
    fn float(&self) -> Res<f64> {
        match self {
            Int(n) => n.to_f64().filter(|f| f.is_finite()).ok_or(TOO_LARGE),
            Float(f) => Ok(*f),
        }
    }

    fn print(&self) -> Res<String> {
        match self {
            // 10 bits hold three digits, so this skips the slow conversion of hopeless cases.
            Int(n) if n.bits() as usize / 10 * 3 > MAX_DIGITS => Err(TOO_LONG),
            Int(n) => Some(n.to_string()).filter(|s| s.trim_start_matches('-').len() <= MAX_DIGITS).ok_or(TOO_LONG),
            Float(f) => Ok(print_float(*f)),
        }
    }
}

/// Python's `repr`: shortest digits that round-trip, exponents from 1e16 and below 1e-4.
fn print_float(f: f64) -> String {
    if !f.is_finite() {
        return if f.is_nan() {
            "nan"
        } else if f > 0.0 {
            "inf"
        } else {
            "-inf"
        }
        .into();
    }
    let science = format!("{f:e}");
    let (digits, exponent) = science.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if f != 0.0 && !(-4..16).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{digits}e{sign}{:02}", exponent.abs());
    }
    format!("{f:?}")
}

#[derive(Clone)]
enum Token {
    Number(Number),
    Op(&'static str),
}

const OPERATORS: [&str; 14] = ["**", "<<", ">>", "//", "+", "-", "*", "/", "%", "|", "&", "^", "~", "("];

fn tokenize(text: &str) -> Res<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() && !rest.starts_with('#') {
        let used = if rest.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            let (number, used) = number(rest)?;
            tokens.push(Token::Number(number));
            used
        } else {
            let op = OPERATORS.iter().chain(&[")"]).find(|op| rest.starts_with(**op)).ok_or(NotMath)?;
            // Never supported; without this, 7//2 would read as a mistyped division.
            if *op == "//" {
                return Err(NotMath);
            }
            tokens.push(Token::Op(op));
            op.len()
        };
        rest = rest[used..].trim_start();
    }
    Ok(tokens)
}

fn number(text: &str) -> Res<(Number, usize)> {
    let radix = match text.as_bytes() {
        [b'0', b'x' | b'X', ..] => 16,
        [b'0', b'o' | b'O', ..] => 8,
        [b'0', b'b' | b'B', ..] => 2,
        _ => 10,
    };
    let start = if radix == 10 { 0 } else { 2 };
    let mut end = start + digits(&text[start..], radix);
    let mut float = false;
    if radix == 10 {
        if text[end..].starts_with('.') {
            float = true;
            end += 1;
            end += digits(&text[end..], 10);
        }
        if text[end..].starts_with(['e', 'E']) {
            let signed = end + 1 + usize::from(text[end + 1..].starts_with(['+', '-']));
            let exponent = digits(&text[signed..], 10);
            if exponent > 0 {
                float = true;
                end = signed + exponent;
            }
        }
    }
    let written = &text[start..end];
    // Python's rules for "_" are about it standing between digits.
    if written.is_empty()
        || written == "."
        || written.ends_with('_')
        || written.contains("__")
        || (radix == 10 && written.starts_with('_'))
        || text[end..].starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.')
    {
        return Err(NotMath);
    }
    let plain = written.replace('_', "");
    if float {
        return Ok((Float(plain.parse().map_err(|_| NotMath)?), end));
    }
    if radix == 10 && plain.len() > MAX_DIGITS {
        return Err(Error("Input rejected. Integer too large, exceeds system conversion limits."));
    }
    let zeros_only = plain.bytes().all(|b| b == b'0');
    if radix == 10 && plain.len() > 1 && plain.starts_with('0') && !zeros_only {
        return Err(NotMath);
    }
    Ok((Int(BigInt::from_str_radix(&plain, radix).map_err(|_| NotMath)?), end))
}

fn digits(text: &str, radix: u32) -> usize {
    text.find(|c: char| !c.is_digit(radix) && c != '_').unwrap_or(text.len())
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn op(&self) -> Option<&'static str> {
        match self.tokens.get(self.at) {
            Some(Token::Op(op)) => Some(op),
            _ => None,
        }
    }

    /// Precedence climbing; `floor` is the weakest operator to take.
    fn expression(&mut self, floor: u8) -> Res<Number> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(NotMath);
        }
        let mut left = self.operand()?;
        while let Some(op) = self.op() {
            let strength = match op {
                "|" => 1,
                "^" => 2,
                "&" => 3,
                "<<" | ">>" => 4,
                "+" | "-" => 5,
                "*" | "/" | "%" => 6,
                "**" => 8,
                _ => break,
            };
            if strength < floor {
                break;
            }
            self.at += 1;
            // "**" groups to the right and lets a sign follow: 2**-1.
            let right = self.expression(if op == "**" { 7 } else { strength + 1 })?;
            left = apply(op, left, right)?;
        }
        self.depth -= 1;
        Ok(left)
    }

    fn operand(&mut self) -> Res<Number> {
        let token = self.tokens.get(self.at).cloned().ok_or(NotMath)?;
        self.at += 1;
        match token {
            Token::Number(n) => Ok(n),
            Token::Op("(") => {
                let value = self.expression(0)?;
                if self.op() != Some(")") {
                    return Err(NotMath);
                }
                self.at += 1;
                Ok(value)
            }
            // Signs bind looser than "**": -2**2 is -4.
            Token::Op(sign @ ("-" | "+" | "~")) => match (sign, self.expression(7)?) {
                ("+", value) => Ok(value),
                ("-", Int(n)) => Ok(Int(-n)),
                ("-", Float(f)) => Ok(Float(-f)),
                (_, Int(n)) => Ok(Int(-n - 1)),
                (_, Float(_)) => Err(WHOLE_ONLY),
            },
            Token::Op(_) => Err(NotMath),
        }
    }
}

const WHOLE_ONLY: Stop = Error("Bitwise operators need whole numbers.");

fn apply(op: &str, a: Number, b: Number) -> Res<Number> {
    if let (Int(a), Int(b)) = (&a, &b) {
        return match op {
            "+" => Ok(Int(a + b)),
            "-" => Ok(Int(a - b)),
            "*" => Ok(Int(a * b)),
            "/" => divide(a, b),
            "%" if b.is_zero() => Err(DIVISION_BY_ZERO),
            // Python's remainder has the divisor's sign.
            "%" => Ok(Int(((a % b) + b) % b)),
            "**" => power(a, b),
            "&" => Ok(Int(a & b)),
            "|" => Ok(Int(a | b)),
            "^" => Ok(Int(a ^ b)),
            "<<" | ">>" if b.is_negative() => Err(NotMath),
            "<<" if a.is_zero() => Ok(Int(BigInt::zero())),
            "<<" => b.to_u32().filter(|b| *b <= 100_000).map(|b| Int(a << b)).ok_or(TOO_LARGE),
            ">>" => Ok(Int(match b.to_u64() {
                Some(b) => a >> b,
                None => BigInt::from(if a.is_negative() { -1 } else { 0 }),
            })),
            _ => Err(NotMath),
        };
    }
    if matches!(op, "&" | "|" | "^" | "<<" | ">>") {
        return Err(WHOLE_ONLY);
    }
    let (a, b) = (a.float()?, b.float()?);
    Ok(Float(match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "/" | "%" if b == 0.0 => return Err(DIVISION_BY_ZERO),
        "/" => a / b,
        "%" => {
            let rest = a % b;
            if rest != 0.0 && (rest < 0.0) != (b < 0.0) { rest + b } else { rest.copysign(b) }
        }
        "**" => float_power(a, b)?,
        _ => return Err(NotMath),
    }))
}

fn float_power(a: f64, b: f64) -> Res<f64> {
    if a == 0.0 && b < 0.0 {
        return Err(DIVISION_BY_ZERO);
    }
    let result = a.powf(b);
    if result.is_nan() && !a.is_nan() && !b.is_nan() {
        return Err(Error("The result isn't a real number."));
    }
    if result.is_infinite() && a.is_finite() && b.is_finite() { Err(TOO_LARGE) } else { Ok(result) }
}

fn power(a: &BigInt, b: &BigInt) -> Res<Number> {
    if b.is_negative() {
        return Ok(Float(float_power(Int(a.clone()).float()?, Int(b.clone()).float()?)?));
    }
    if a.abs() <= BigInt::one() {
        let odd = b.bit(0);
        return Ok(Int(if b.is_zero() || (a.is_negative() && !odd) { BigInt::one() } else { a.clone() }));
    }
    match b.to_u32() {
        Some(b) if b <= 100_000 => {
            if a.bits() * u64::from(b) > 4_000_000 {
                Err(TOO_LONG)
            } else {
                Ok(Int(a.pow(b)))
            }
        }
        _ => Err(TOO_LARGE),
    }
}

/// Division of whole numbers, rounded once like Python's.
fn divide(a: &BigInt, b: &BigInt) -> Res<Number> {
    if b.is_zero() {
        return Err(DIVISION_BY_ZERO);
    }
    if a.is_zero() {
        return Ok(Float(0.0));
    }
    let shift = 66 + b.bits() as i64 - a.bits() as i64;
    let (top, bottom) = if shift >= 0 { (a.abs() << shift, b.abs()) } else { (a.abs(), b.abs() << -shift) };
    let mut quotient = &top / &bottom;
    if quotient.clone() * bottom != top {
        // Below the rounding position: only says "a bit more than this".
        quotient |= BigInt::one();
    }
    let mut value = quotient.to_f64().unwrap_or(f64::INFINITY);
    let mut left = -shift;
    while left != 0 && value != 0.0 && value.is_finite() {
        let step = left.clamp(-1000, 1000);
        value *= 2f64.powi(step as i32);
        left -= step;
    }
    if value.is_infinite() {
        return Err(TOO_LARGE);
    }
    Ok(Float(if (a.sign() == Sign::Minus) != (b.sign() == Sign::Minus) { -value } else { value }))
}

#[cfg(test)]
mod tests {
    use super::evaluate;

    #[track_caller]
    fn is(text: &str, value: &str) {
        assert_eq!(evaluate(text), Ok(Some(value.to_owned())), "{text}");
    }

    #[test]
    fn same_answers_as_python() {
        for (text, value) in [
            ("2**10", "1024"),
            ("0xff ^ 3", "252"),
            ("-5 + 3", "-2"),
            ("-2**2", "-4"),
            ("2**-1", "0.5"),
            ("2**3**2", "512"),
            ("-7 % 3", "2"),
            ("7 % -3", "-2"),
            ("-7.5 % 2", "0.5"),
            ("6/3", "2.0"),
            ("1/3", "0.3333333333333333"),
            ("10**25/3", "3.3333333333333333e+24"),
            ("(2**60+1)/(2**59+1)", "2.0"),
            ("1e16", "1e+16"),
            ("1e15", "1000000000000000.0"),
            ("0.0001", "0.0001"),
            ("0.00001", "1e-05"),
            ("1.5e300*1e10", "inf"),
            ("~5 & 0b1111", "10"),
            ("1_000 << 2", "4000"),
            ("-9 >> 1", "-5"),
            (".5 + 1.", "1.5"),
            ("1 | 6 ^ 3 & 5", "7"),
            ("2 * (3 + 4) # comment", "14"),
            ("00", "0"),
            ("(-1)**1000001", "-1"),
            ("2**100", "1267650600228229401496703205376"),
        ] {
            is(text, value);
        }
    }

    #[test]
    fn leaves_commands_alone() {
        for text in ["cwd", "encrypt a b", "", "7 // 2", "1 2", "(1", "08", "1 << -1", "3j", "1,2", "5abc", "1__0", "-"]
        {
            assert_eq!(evaluate(text), Ok(None), "{text}");
        }
    }

    #[test]
    fn refuses_what_it_cannot_finish() {
        for text in ["9**999999", "1/0", "1%0", "9**99999", "10.0**400", "(9**9999)**99999", "1.5 & 2", "0.0**-1"] {
            assert!(evaluate(text).is_err(), "{text}");
        }
        assert!(evaluate(&"9".repeat(10_001)).is_err());
        assert_eq!(evaluate(&"(".repeat(100_000)), Ok(None));
        assert_eq!(evaluate(&"-".repeat(100_000)), Ok(None));
    }
}

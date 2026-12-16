//! Numeric graph expressions only. Never run asset text as Luau.
use super::*;

#[test]
fn numeric_graph_formulas_reject_invalid_inputs_and_bound_work() {
    let defaults = serde_json::Map::from_iter([("rate".into(), json!(3.))]);
    let parse = |s: &str| Formula::parse(s, &defaults);
    assert_eq!(
        parse("-rate + 3 * (4 - 1) / 2").unwrap().evaluate(None),
        Some(1.5)
    );
    for invalid in [
        "",
        "missing",
        "rate()",
        "rate; 0",
        "math.clamp(1,2)",
        "2 +",
        "1..0",
    ] {
        assert!(parse(invalid).is_none(), "{invalid}");
    }
    assert!(parse(&format!("{}1{}", "(".repeat(40), ")".repeat(40))).is_none());
    assert!(parse(&format!("{}1", "1+".repeat(100))).is_none());
    for invalid in ["rate/0", "math.clamp(rate, 5, 1)"] {
        assert!(parse(invalid).unwrap().evaluate(None).is_none());
    }
}

#[test]
fn graph_math_matches_luau() {
    let lua = Lua::new();
    let defaults = serde_json::Map::new();
    for expression in [
        "-2^2 + 2^3^2",
        "2^-3",
        "-7%3 + 7%-3",
        "-9//2",
        "1.25e-2 + .5E+1",
        "math.lerp(-3, 9, .25)",
        "math.map(3, 1, 5, -2, 8)",
        "math.max(-3, math.min(1, 8, -1), -4)",
        "math.min(5)",
        "math.sqrt(math.abs(-9)) + math.round(-1.5) + math.sign(0)",
        "math.floor(-1.1) + math.ceil(2.3)",
        "math.sin(math.pi/2) + math.cos(0)",
        "math.deg(math.atan2(1, 1))",
        "math.pow(3, 2) + math.rad(90)",
    ] {
        let expected = lua
            .load(format!("return {expression}"))
            .eval::<f64>()
            .unwrap();
        let actual = Formula::parse(expression, &defaults)
            .unwrap()
            .evaluate(None)
            .unwrap();
        assert!(
            (actual - expected).abs() < 1e-12,
            "{expression}: {actual} vs {expected}"
        );
    }
    for invalid in [
        "math.min()",
        "math.abs(1,2)",
        "math.max(1,)",
        "math.random()",
        "1e+",
        "2^^2",
    ] {
        assert!(Formula::parse(invalid, &defaults).is_none(), "{invalid}");
    }
    for invalid in ["math.sqrt(-1)", "3%0", "2//0", "math.map(1,0,0,1,2)"] {
        assert!(Formula::parse(invalid, &defaults)
            .unwrap()
            .evaluate(None)
            .is_none());
    }
}

pub(super) struct Formula(Vec<Op>);
enum Op {
    Number(f64),
    Param(String, f64),
    Neg,
    Binary(u8),
    UnaryMath(fn(f64) -> f64),
    BinaryMath(fn(f64, f64) -> f64),
    Lerp,
    Map,
    Clamp,
}

struct Parser<'a> {
    rest: &'a str,
    defaults: &'a serde_json::Map<String, Json>,
    code: Vec<Op>,
}

impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(tail) = self.rest.strip_prefix(token) {
            self.rest = tail;
            true
        } else {
            false
        }
    }

    fn math(&mut self, depth: usize) -> Option<()> {
        let len = self
            .rest
            .bytes()
            .take_while(u8::is_ascii_alphanumeric)
            .count();
        let (name, rest) = self.rest.split_at(len);
        self.rest = rest;
        if name == "pi" {
            self.code.push(Op::Number(std::f64::consts::PI));
            return Some(());
        }
        self.eat("(").then_some(())?;
        self.expr(0, depth + 1)?;
        if matches!(name, "min" | "max") {
            // Fold as we go: argument count doesn't increase the evaluation stack.
            while self.eat(",") {
                self.expr(0, depth + 1)?;
                self.code.push(Op::BinaryMath(if name == "min" {
                    f64::min
                } else {
                    f64::max
                }));
            }
            return self.eat(")").then_some(());
        }
        let (arity, op) = match name {
            "abs" => (1, Op::UnaryMath(f64::abs)),
            "sqrt" => (1, Op::UnaryMath(f64::sqrt)),
            "round" => (1, Op::UnaryMath(f64::round)),
            "floor" => (1, Op::UnaryMath(f64::floor)),
            "ceil" => (1, Op::UnaryMath(f64::ceil)),
            "sign" => (1, Op::UnaryMath(|x| if x == 0. { 0. } else { x.signum() })),
            "sin" => (1, Op::UnaryMath(f64::sin)),
            "cos" => (1, Op::UnaryMath(f64::cos)),
            "tan" => (1, Op::UnaryMath(f64::tan)),
            "asin" => (1, Op::UnaryMath(f64::asin)),
            "acos" => (1, Op::UnaryMath(f64::acos)),
            "atan" => (1, Op::UnaryMath(f64::atan)),
            "deg" => (1, Op::UnaryMath(f64::to_degrees)),
            "rad" => (1, Op::UnaryMath(f64::to_radians)),
            "atan2" => (2, Op::BinaryMath(f64::atan2)),
            "pow" => (2, Op::BinaryMath(f64::powf)),
            "clamp" => (3, Op::Clamp),
            "lerp" => (3, Op::Lerp),
            "map" => (5, Op::Map),
            _ => return None,
        };
        for _ in 1..arity {
            self.eat(",").then_some(())?;
            self.expr(0, depth + 1)?;
        }
        self.eat(")").then_some(())?;
        self.code.push(op);
        Some(())
    }

    fn expr(&mut self, min: u8, depth: usize) -> Option<()> {
        if depth >= 32 || self.code.len() >= 128 {
            return None;
        }
        if self.eat("-") {
            self.expr(3, depth + 1)?;
            self.code.push(Op::Neg);
        } else if self.eat("(") {
            self.expr(0, depth + 1)?;
            self.eat(")").then_some(())?;
        } else if self.eat("math.") {
            self.math(depth)?;
        } else {
            let first = *self.rest.as_bytes().first()?;
            let numeric = first.is_ascii_digit() || first == b'.';
            let len = self
                .rest
                .bytes()
                .take_while(|b| {
                    if numeric {
                        b.is_ascii_digit() || *b == b'.'
                    } else {
                        b.is_ascii_alphanumeric() || *b == b'_'
                    }
                })
                .count();
            if len == 0 {
                return None;
            }
            let mut len = len;
            if numeric && self.rest[len..].starts_with(['e', 'E']) {
                len += 1;
                if self.rest[len..].starts_with(['+', '-']) {
                    len += 1;
                }
                len += self.rest[len..]
                    .bytes()
                    .take_while(u8::is_ascii_digit)
                    .count();
            }
            let (token, rest) = self.rest.split_at(len);
            self.rest = rest;
            self.code.push(if numeric {
                let n = token.parse::<f64>().ok()?;
                Op::Number(n.is_finite().then_some(n)?)
            } else {
                Op::Param(token.to_owned(), self.defaults.get(token)?.as_f64()?)
            });
        }
        loop {
            self.rest = self.rest.trim_start();
            let Some(&op) = self.rest.as_bytes().first() else {
                break;
            };
            let priority = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' | b'%' => 2,
                b'^' => 4,
                _ => break,
            };
            if priority < min {
                break;
            }
            let floor_div = self.rest.starts_with("//");
            self.rest = &self.rest[if floor_div { 2 } else { 1 }..];
            self.expr(if op == b'^' { priority } else { priority + 1 }, depth + 1)?;
            self.code.push(if floor_div {
                Op::BinaryMath(|a, b| (a / b).floor())
            } else {
                Op::Binary(op)
            });
        }
        Some(())
    }
}

impl Formula {
    pub(super) fn parse(text: &str, defaults: &serde_json::Map<String, Json>) -> Option<Self> {
        if text.len() > 2048 {
            return None;
        }
        let mut parser = Parser {
            rest: text,
            defaults,
            code: Vec::new(),
        };
        parser.expr(0, 0)?;
        (parser.rest.is_empty() && parser.code.len() <= 128).then_some(Self(parser.code))
    }

    pub(super) fn evaluate(&self, params: Option<&mlua::Table>) -> Option<f64> {
        let mut stack = [0f64; 64];
        let mut n = 0;
        for op in &self.0 {
            let v = match op {
                Op::Number(v) => *v,
                Op::Param(key, default) => match params {
                    Some(p) => match p.raw_get::<Value>(key.as_str()).ok()? {
                        Value::Integer(i) => i as f64,
                        Value::Number(x) => x,
                        Value::Nil => *default,
                        _ => return None,
                    },
                    None => *default,
                },
                Op::Neg => {
                    n -= 1;
                    -stack[n]
                }
                Op::Binary(op) => {
                    n -= 2;
                    let (x, y) = (stack[n], stack[n + 1]);
                    match op {
                        b'+' => x + y,
                        b'-' => x - y,
                        b'*' => x * y,
                        b'/' => x / y,
                        b'%' => x - (x / y).floor() * y,
                        b'^' => x.powf(y),
                        _ => return None,
                    }
                }
                Op::UnaryMath(f) => {
                    n -= 1;
                    f(stack[n])
                }
                Op::BinaryMath(f) => {
                    n -= 2;
                    f(stack[n], stack[n + 1])
                }
                Op::Lerp => {
                    n -= 3;
                    let (a, b, t) = (stack[n], stack[n + 1], stack[n + 2]);
                    if t == 1. {
                        b
                    } else {
                        a + (b - a) * t
                    }
                }
                Op::Map => {
                    n -= 5;
                    let s = &stack[n..];
                    s[3] + (s[0] - s[1]) * (s[4] - s[3]) / (s[2] - s[1])
                }
                Op::Clamp => {
                    n -= 3;
                    if stack[n + 1] > stack[n + 2] {
                        return None;
                    }
                    stack[n].clamp(stack[n + 1], stack[n + 2])
                }
            };
            if !v.is_finite() {
                return None;
            }
            *stack.get_mut(n)? = v;
            n += 1;
        }
        Some(stack[0])
    }
}

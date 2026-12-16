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

pub(super) struct Formula(Vec<Op>);
enum Op {
    Number(f64),
    Param(String, f64),
    Neg,
    Binary(u8),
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
        } else if self.eat("math.clamp") {
            for token in ["(", ",", ","] {
                self.eat(token).then_some(())?;
                self.expr(0, depth + 1)?;
            }
            self.eat(")").then_some(())?;
            self.code.push(Op::Clamp);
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
                b'*' | b'/' => 2,
                _ => break,
            };
            if priority < min {
                break;
            }
            self.rest = &self.rest[1..];
            self.expr(priority + 1, depth + 1)?;
            self.code.push(Op::Binary(op));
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
                        _ => return None,
                    }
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

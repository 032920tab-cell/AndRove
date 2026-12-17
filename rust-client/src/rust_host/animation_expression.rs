//! Graph expressions driving numeric inputs. Never run asset text as Luau.
use super::*;

#[test]
fn multiline_graphs_resolve_locals_and_early_returns() {
    let lua = Lua::new();
    let defaults = serde_json::Map::from_iter([("Speed".into(), json!(2.))]);
    for text in [
        "local x = Speed / 8\nlocal y = math.clamp(x,0,1)\nreturn y*y",
        "local Speed = Speed+1; local Speed = Speed*2; return Speed",
        "local x = Speed > 2\nif x then return 1 elseif Speed==2 then return .5 else return 0 end",
        "if Speed == 0 then return 8 end\nlocal v=16/Speed\nreturn v",
        "local state=if Speed>2 then 'fast' else 'slow'\nreturn if state=='slow' then 0 else Speed",
    ] {
        let formula = Formula::parse(text, &defaults).unwrap_or_else(|| panic!("{text}"));
        for speed in [0., 2., 6., 11.] {
            lua.globals().set("Speed", speed).unwrap();
            let expected = lua.load(text).eval::<f64>().unwrap();
            assert_eq!(
                formula.evaluate(Some(&lua.globals())),
                Some(expected),
                "{text}"
            );
        }
    }
    assert_eq!(
        Formula::parse("local a=Speed/2\nif a>0 then a else 0 end", &defaults)
            .unwrap()
            .evaluate(None),
        Some(1.)
    );
    for bad in [
        "local x=x+1 return x",
        "local if=2 return 1",
        "local x=2",
        "local x=1 x=4 return x",
        "if true then local x=3 return x end",
        "if true then return 1 end",
        "if true then return 1 elseif false then 2 else 3",
    ] {
        assert!(Formula::parse(bad, &defaults).is_none(), "{bad}");
    }
}

#[test]
fn conditional_graph_inputs_match_luau_and_skip_inactive_branches() {
    let lua = Lua::new();
    let defaults = serde_json::Map::from_iter([
        ("Speed".into(), json!(3.)),
        ("Grounded".into(), json!(true)),
        ("Mode".into(), json!("walk")),
        ("order".into(), json!(4.)),
    ]);
    let params = lua.create_table().unwrap();
    for (mode, grounded, speed) in [("walk", true, 3.), ("run", false, 12.), ("stop", true, 0.)] {
        params.set("Mode", mode).unwrap();
        params.set("Grounded", grounded).unwrap();
        params.set("Speed", speed).unwrap();
        params.set("order", 4.).unwrap();
        for source in [
            "if Speed > 10 then 2 elseif Speed >= 2 then 1 else 0",
            "Grounded and Speed or 100",
            "if not Grounded or Mode == 'stop' then 0 else Speed / 2",
            "if Speed ~= 0 and 10 / Speed > 1 then 3 else 5",
            "if Mode == 'walk' and Grounded == true then order else -1",
            "if false and 1/0 then 3 else 0 or 4",
            "if nil or not false and Speed <= 4 then 7 else 9",
            "if Speed < 2 + 1 then (if Grounded then 8 else 4) else 5",
        ] {
            let expected = lua
                .load(format!("return {source}"))
                .set_environment(params.clone())
                .eval::<f64>()
                .unwrap();
            let formula = Formula::parse(source, &defaults).unwrap_or_else(|| panic!("{source}"));
            assert_eq!(formula.evaluate(Some(&params)), Some(expected), "{source}");
        }
    }
    for bad in [
        "if true then 1",
        "if then 1 else 2",
        "false or",
        "if true then 1 else unknown()",
    ] {
        assert!(Formula::parse(bad, &defaults).is_none());
    }
}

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
    Local(usize),
    Return,
    Number(f64),
    Param(String, Json),
    Bool(bool),
    Nil,
    Text(String),
    Not,
    Compare(&'static str),
    Jump(usize),
    Branch(usize),
    Short(bool, usize),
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
    locals: Vec<&'a str>,
}

impl Parser<'_> {
    // Initializers leave their result on the stack. Later reads duplicate
    // that slot, so a local is computed once and cannot mutate parameters.
    fn program(&mut self) -> Option<()> {
        loop {
            if self.keyword("local") {
                self.rest = self.rest.trim_start();
                let len = self
                    .rest
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                let (name, rest) = self.rest.split_at(len);
                if name.as_bytes().first()?.is_ascii_digit()
                    || self.locals.len() >= 32
                    || matches!(
                        name,
                        "and"
                            | "break"
                            | "do"
                            | "else"
                            | "elseif"
                            | "end"
                            | "false"
                            | "for"
                            | "function"
                            | "if"
                            | "in"
                            | "local"
                            | "nil"
                            | "not"
                            | "or"
                            | "repeat"
                            | "return"
                            | "then"
                            | "true"
                            | "until"
                            | "while"
                    )
                {
                    return None;
                }
                self.rest = rest;
                self.eat("=").then_some(())?;
                self.expr(0, 0)?;
                self.locals.push(name);
                self.eat(";");
            } else if self.keyword("if") {
                // At statement level an unmatched branch can fall through
                // to subsequent declarations or a final result.
                let mut requires_end = false;
                loop {
                    self.expr(0, 1)?;
                    self.keyword("then").then_some(())?;
                    let branch = self.code.len();
                    self.code.push(Op::Branch(0));
                    requires_end |= self.keyword("return");
                    self.expr(0, 1)?;
                    self.eat(";");
                    self.code.push(Op::Return);
                    self.code[branch] = Op::Branch(self.code.len());
                    if self.keyword("elseif") {
                        continue;
                    }
                    if self.keyword("else") {
                        requires_end |= self.keyword("return");
                        self.expr(0, 1)?;
                        self.eat(";");
                        if !self.keyword("end") && requires_end {
                            return None;
                        }
                        self.eat(";");
                        return Some(());
                    }
                    self.keyword("end").then_some(())?;
                    self.eat(";");
                    break;
                }
            } else {
                self.keyword("return");
                self.expr(0, 0)?;
                self.eat(";");
                return Some(());
            }
        }
    }

    fn keyword(&mut self, word: &str) -> bool {
        let Some(tail) = self.rest.trim_start().strip_prefix(word) else {
            return false;
        };
        if tail.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            return false;
        }
        self.rest = tail;
        true
    }

    fn conditional(&mut self, depth: usize) -> Option<()> {
        if depth >= 32 {
            return None;
        }
        self.expr(0, depth + 1)?;
        self.keyword("then").then_some(())?;
        let branch = self.code.len();
        self.code.push(Op::Branch(0));
        self.expr(0, depth + 1)?;
        let exit = self.code.len();
        self.code.push(Op::Jump(0));
        self.code[branch] = Op::Branch(self.code.len());
        if self.keyword("elseif") {
            self.conditional(depth + 1)?;
        } else {
            self.keyword("else").then_some(())?;
            self.expr(0, depth + 1)?;
        }
        self.code[exit] = Op::Jump(self.code.len());
        Some(())
    }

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
        self.rest = self.rest.trim_start();
        if self.keyword("if") {
            self.conditional(depth)?;
        } else if self.keyword("not") {
            self.expr(6, depth + 1)?;
            self.code.push(Op::Not);
        } else if self.keyword("true") {
            self.code.push(Op::Bool(true));
        } else if self.keyword("false") {
            self.code.push(Op::Bool(false));
        } else if self.keyword("nil") {
            self.code.push(Op::Nil);
        } else if self.rest.starts_with(['"', '\'']) {
            let quote = self.rest.as_bytes()[0] as char;
            let mut text = String::new();
            let mut chars = self.rest[1..].chars();
            loop {
                let c = chars.next()?;
                if c == quote {
                    break;
                }
                text.push(match c {
                    '\\' => match chars.next()? {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        c @ ('\\' | '\'' | '"') => c,
                        _ => return None,
                    },
                    '\r' | '\n' => return None,
                    _ => c,
                });
            }
            self.rest = chars.as_str();
            self.code.push(Op::Text(text));
        } else if self.eat("-") {
            self.expr(6, depth + 1)?;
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
            } else if let Some(slot) = self.locals.iter().rposition(|name| *name == token) {
                Op::Local(slot)
            } else {
                if matches!(
                    token,
                    "then" | "elseif" | "else" | "and" | "or" | "local" | "return" | "end"
                ) {
                    return None;
                }
                let default = self.defaults.get(token)?;
                if !(default.is_number() || default.is_boolean() || default.is_string()) {
                    return None;
                }
                Op::Param(token.to_owned(), default.clone())
            });
        }
        loop {
            self.rest = self.rest.trim_start();
            let is_or = min <= 1 && self.keyword("or");
            if is_or || (min <= 2 && self.keyword("and")) {
                let at = self.code.len();
                self.code.push(Op::Short(is_or, 0));
                self.expr(if is_or { 2 } else { 3 }, depth + 1)?;
                self.code[at] = Op::Short(is_or, self.code.len());
                continue;
            }
            if min <= 3 {
                if let Some(cmp) = ["==", "~=", "<=", ">=", "<", ">"]
                    .into_iter()
                    .find(|op| self.eat(op))
                {
                    self.expr(4, depth + 1)?;
                    self.code.push(Op::Compare(cmp));
                    continue;
                }
            }
            let Some(&op) = self.rest.as_bytes().first() else {
                break;
            };
            let priority = match op {
                b'+' | b'-' => 4,
                b'*' | b'/' | b'%' => 5,
                b'^' => 7,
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
            locals: Vec::new(),
        };
        parser.program()?;
        (parser.rest.trim().is_empty() && parser.code.len() <= 128).then_some(Self(parser.code))
    }

    pub(super) fn evaluate(&self, params: Option<&mlua::Table>) -> Option<f64> {
        // Direct speed and position wires need no typed stack.
        match self.0.as_slice() {
            [Op::Number(v)] => return Some(*v),
            [Op::Param(key, default)] => {
                return match params {
                    None => default.as_f64(),
                    Some(p) => match p.raw_get::<Value>(key.as_str()).ok()? {
                        Value::Nil => default.as_f64(),
                        Value::Number(v) if v.is_finite() => Some(v),
                        Value::Integer(v) => Some(v as f64),
                        _ => None,
                    },
                }
            }
            _ => self.run(params),
        }
    }

    fn run(&self, params: Option<&mlua::Table>) -> Option<f64> {
        use Scalar::*;
        let mut stack = [const { Nil }; 64];
        let mut n: usize = 0;
        let mut pc = 0;
        while let Some(op) = self.0.get(pc) {
            pc += 1;
            let value = match op {
                Op::Local(slot) => stack[*slot].clone(),
                Op::Return => return stack[n - 1].number(),
                Op::Jump(to) => {
                    pc = *to;
                    continue;
                }
                Op::Branch(to) => {
                    n -= 1;
                    if !stack[n].truth() {
                        pc = *to;
                    }
                    continue;
                }
                Op::Short(test, to) => {
                    if stack[n - 1].truth() == *test {
                        pc = *to;
                    } else {
                        n -= 1;
                    }
                    continue;
                }
                Op::Bool(v) => Bool(*v),
                Op::Nil => Nil,
                Op::Text(v) => Text(v.as_bytes()),
                Op::Param(key, default) => {
                    let param = match params {
                        Some(p) => p.raw_get::<Value>(key.as_str()).ok()?,
                        None => Value::Nil,
                    };
                    match param {
                        Value::Boolean(v) => Bool(v),
                        Value::String(v) => RuntimeText(v),
                        Value::Integer(v) => Num(v as f64),
                        Value::Number(v) if v.is_finite() => Num(v),
                        Value::Nil => match default {
                            Json::String(s) => Text(s.as_bytes()),
                            Json::Bool(b) => Bool(*b),
                            _ => Num(default.as_f64()?),
                        },
                        _ => return None,
                    }
                }
                Op::Not => {
                    n -= 1;
                    Bool(!stack[n].truth())
                }
                Op::Compare(cmp) => {
                    n -= 2;
                    let (a, b) = (&stack[n], &stack[n + 1]);
                    Bool(match *cmp {
                        "==" => a.equal(b),
                        "~=" => !a.equal(b),
                        "<" => a.number()? < b.number()?,
                        ">" => a.number()? > b.number()?,
                        "<=" => a.number()? <= b.number()?,
                        ">=" => a.number()? >= b.number()?,
                        _ => return None,
                    })
                }
                _ => {
                    let v = match op {
                        Op::Number(v) => *v,
                        Op::Neg => {
                            n -= 1;
                            -stack[n].number()?
                        }
                        Op::Binary(op) => {
                            n -= 2;
                            let (x, y) = (stack[n].number()?, stack[n + 1].number()?);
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
                            f(stack[n].number()?)
                        }
                        Op::BinaryMath(f) => {
                            n -= 2;
                            f(stack[n].number()?, stack[n + 1].number()?)
                        }
                        Op::Lerp => {
                            n -= 3;
                            let (a, b, t) = (
                                stack[n].number()?,
                                stack[n + 1].number()?,
                                stack[n + 2].number()?,
                            );
                            if t == 1. {
                                b
                            } else {
                                a + (b - a) * t
                            }
                        }
                        Op::Map => {
                            n -= 5;
                            let s = &stack[n..];
                            s[3].number()?
                                + (s[0].number()? - s[1].number()?)
                                    * (s[4].number()? - s[3].number()?)
                                    / (s[2].number()? - s[1].number()?)
                        }
                        Op::Clamp => {
                            n -= 3;
                            if stack[n + 1].number()? > stack[n + 2].number()? {
                                return None;
                            }
                            stack[n]
                                .number()?
                                .clamp(stack[n + 1].number()?, stack[n + 2].number()?)
                        }
                        _ => return None,
                    };
                    if !v.is_finite() {
                        return None;
                    }
                    Num(v)
                }
            };
            *stack.get_mut(n)? = value;
            n += 1;
        }
        stack[n - 1].number()
    }
}

#[derive(Clone)]
enum Scalar<'a> {
    Nil,
    Bool(bool),
    Num(f64),
    Text(&'a [u8]),
    RuntimeText(mlua::LuaString),
}
impl Scalar<'_> {
    fn number(&self) -> Option<f64> {
        if let Self::Num(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    fn truth(&self) -> bool {
        !matches!(self, Self::Nil | Self::Bool(false))
    }
    fn equal(&self, other: &Self) -> bool {
        use Scalar::*;
        match (self, other) {
            (Nil, Nil) => true,
            (Bool(a), Bool(b)) => a == b,
            (Num(a), Num(b)) => a == b,
            (Text(a), Text(b)) => a == b,
            (RuntimeText(a), RuntimeText(b)) => a == b,
            (Text(a), RuntimeText(b)) | (RuntimeText(b), Text(a)) => *a == b.as_bytes().as_ref(),
            _ => false,
        }
    }
}

//! Graph expressions driving numeric inputs. Never run asset text as Luau.
use super::*;
use crate::rust_host::cframe::{self, CFrameValue};

#[test]
fn graph_cframe_math_matches_luau() {
    let lua = Lua::new();
    crate::rust_host::cframe::install(&lua).unwrap();
    crate::rust_host::numeric::install(&lua).unwrap();
    let defaults = serde_json::Map::new();
    for expression in [
        "CFrame.identity.LookVector.Z",
        "CFrame.new(Vector3.new(1,2,3)).Position.Magnitude",
        "CFrame.new(Vector3.zero,Vector3.xAxis).LookVector.X",
        "(CFrame.Angles(0,math.pi/2,0)*Vector3.xAxis).Z",
        "(CFrame.new(1,2,3)*CFrame.Angles(.5,.1,.2)).UpVector.Y",
        "(CFrame.Angles(.2,.4,.6)*CFrame.new(1,2,3)).X",
        "(CFrame.new(2,3,4)-Vector3.one).Y",
        "(CFrame.new()+Vector3.one).Rotation.RightVector.X",
    ] {
        let expected = lua
            .load(format!("return {expression}"))
            .eval::<f64>()
            .unwrap();
        let actual = Formula::parse(expression, &defaults).and_then(|f| f.evaluate(None));
        assert!(
            actual.is_some_and(|x| (x - expected).abs() < 1e-6),
            "{expression}: {actual:?} vs {expected}"
        );
    }
}

#[test]
fn vector_graph_inputs_support_components_and_arithmetic() {
    let defaults = serde_json::Map::from_iter([
        ("Move".into(), json!({"$vector3":[3,0,4]})),
        ("Stick".into(), json!({"$vector2":[0.25,0.5]})),
        ("Tint".into(), json!({"$color3":[0.25,0.5,1]})),
    ]);
    for (text, want) in [
        ("Move.Magnitude", 5.),
        ("Move.Unit.Z", 0.8),
        ("(Move - Vector3.new(3,0,0)).Magnitude", 4.),
        ("(2 * Stick + Vector2.xAxis).X", 1.5),
        ("(-Stick / 2).Y", -0.25),
        ("(Vector3.one * Move).Z", 4.),
        ("(Vector2.new(3,4) + Vector2.zero).Unit.X", 0.6),
        ("Color3.fromRGB(255,128,0).G", 128. / 255.),
        ("Tint.R + Color3.new(1,0.5,0).G", 0.75),
        (
            "local v=Move*2\nreturn if v.Magnitude>1 then v.Unit.X else 0",
            0.6,
        ),
    ] {
        let actual = Formula::parse(text, &defaults).and_then(|f| f.evaluate(None));
        assert!(
            actual.is_some_and(|n| (n - want).abs() < 1e-6),
            "{text}: {actual:?}"
        );
    }
    for bad in [
        "Move.R",
        "Stick.Z",
        "(Move + Stick).X",
        "Vector3.zero.Unit.X",
        "Tint.X",
    ] {
        assert!(
            Formula::parse(bad, &defaults)
                .and_then(|f| f.evaluate(None))
                .is_none(),
            "{bad}"
        );
    }
}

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
fn graph_text_combines_defaults_and_runtime_strings_with_bounded_growth() {
    let lua = Lua::new();
    let defaults = serde_json::Map::from_iter([
        ("Mode".into(), json!("walk")),
        ("Suffix".into(), json!("!")),
    ]);
    let text="local state = 'state_'..Mode..Suffix\nreturn if state == 'state_walk!' then 1 elseif state == 'state_run!' then 2 else 0";
    let f = Formula::parse(text, &defaults).unwrap();
    assert_eq!(f.evaluate(None), Some(1.));
    let params = lua.create_table().unwrap();
    params.set("Mode", "run").unwrap();
    assert_eq!(f.evaluate(Some(&params)), Some(2.));
    params.set("Suffix", "?").unwrap();
    assert_eq!(f.evaluate(Some(&params)), Some(0.));
    let doubled = format!(
        "local s='a' {} return if s=='a' then 1 else 0",
        "local s=s..s;".repeat(20)
    );
    assert!(Formula::parse(&doubled, &defaults)
        .unwrap()
        .evaluate(None)
        .is_none());
    for bad in ["Mode..", "Mode...Suffix", "Mode..false"] {
        assert!(Formula::parse(bad, &defaults)
            .and_then(|f| f.evaluate(None))
            .is_none());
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
        "math.log(8,2)+math.log10(100)+math.log(math.exp(2))",
        "math.sinh(.25)+math.cosh(.25)+math.tanh(.25)",
        "math.fmod(-7,3)+math.ldexp(1.25,-3)",
        "(math.modf(-2.75))",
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
    Frame(FrameCtor, usize),
    Tuple(Tuple),
    Construct(Kind, bool),
    Member(&'static str),
    Local(usize),
    Return,
    Number(f64),
    Param(String, Json),
    Bool(bool),
    Nil,
    Text(String),
    Concat,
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
    fn frame(&mut self, depth: usize) -> Option<()> {
        if self.keyword("identity") {
            self.code.push(Op::Frame(FrameCtor::New, 0));
            return Some(());
        }
        let ctor = if self.keyword("new") {
            FrameCtor::New
        } else if self.keyword("Angles") || self.keyword("fromEulerAnglesXYZ") {
            FrameCtor::Angles
        } else if self.keyword("fromOrientation") || self.keyword("fromEulerAnglesYXZ") {
            FrameCtor::Orientation
        } else {
            return None;
        };
        self.eat("(").then_some(())?;
        let mut n = 0;
        if !self.eat(")") {
            loop {
                if n == 12 {
                    return None;
                }
                self.expr(0, depth + 1)?;
                n += 1;
                if !self.eat(",") {
                    break;
                }
            }
            self.eat(")").then_some(())?;
        }
        match (ctor, n) {
            (_, 3) | (FrameCtor::New, 0 | 1 | 2 | 7 | 12) => self.code.push(Op::Frame(ctor, n)),
            _ => return None,
        }
        Some(())
    }

    fn constructor(&mut self, kind: Kind, depth: usize) -> Option<()> {
        let rgb = kind == Kind::Color && self.keyword("fromRGB");
        if rgb || self.keyword("new") {
            self.eat("(").then_some(())?;
            if !rgb && self.eat(")") {
                self.code.push(Op::Tuple(Tuple(kind, [0.; 3])));
                return Some(());
            }
            for i in 0..kind.len() {
                if i > 0 {
                    self.eat(",").then_some(())?;
                }
                self.expr(0, depth + 1)?;
            }
            self.eat(")").then_some(())?;
            self.code.push(Op::Construct(kind, rgb));
        } else {
            if kind == Kind::Color {
                return None;
            }
            let mut v = [0.; 3];
            if self.keyword("one") {
                v[..kind.len()].fill(1.);
            } else if !self.keyword("zero") {
                let axis = ["xAxis", "yAxis", "zAxis"][..kind.len()]
                    .iter()
                    .position(|s| self.keyword(s))?;
                v[axis] = 1.;
            }
            self.code.push(Op::Tuple(Tuple(kind, v)));
        }
        Some(())
    }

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
            "log" if self.eat(",") => {
                self.expr(0, depth + 1)?;
                (
                    1,
                    Op::BinaryMath(|x, base| match base {
                        2. => x.log2(),
                        10. => x.log10(),
                        _ => x.log(base),
                    }),
                )
            }
            "log" => (1, Op::UnaryMath(f64::ln)),
            "log10" => (1, Op::UnaryMath(f64::log10)),
            "exp" => (1, Op::UnaryMath(f64::exp)),
            "sinh" => (1, Op::UnaryMath(f64::sinh)),
            "cosh" => (1, Op::UnaryMath(f64::cosh)),
            "tanh" => (1, Op::UnaryMath(f64::tanh)),
            "modf" => (1, Op::UnaryMath(f64::trunc)),
            "fmod" => (2, Op::BinaryMath(|a, b| a % b)),
            "ldexp" => (2, Op::BinaryMath(scale_exponent)),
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
            self.expr(7, depth + 1)?;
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
            self.expr(7, depth + 1)?;
            self.code.push(Op::Neg);
        } else if self.eat("(") {
            self.expr(0, depth + 1)?;
            self.eat(")").then_some(())?;
        } else if self.eat("math.") {
            self.math(depth)?;
        } else if self.eat("CFrame.") {
            self.frame(depth)?;
        } else if self.eat("Vector3.") {
            self.constructor(Kind::V3, depth)?;
        } else if self.eat("Vector2.") {
            self.constructor(Kind::V2, depth)?;
        } else if self.eat("Color3.") {
            self.constructor(Kind::Color, depth)?;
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
                if !(default.is_number()
                    || default.is_boolean()
                    || default.is_string()
                    || Tuple::decode(default).is_some()
                    || default.get("$cframe").is_some())
                {
                    return None;
                }
                Op::Param(token.to_owned(), default.clone())
            });
        }
        while !self.rest.trim_start().starts_with("..") && self.eat(".") {
            let member = [
                "X",
                "Y",
                "Z",
                "Magnitude",
                "Unit",
                "R",
                "G",
                "B",
                "Position",
                "Rotation",
                "LookVector",
                "UpVector",
                "RightVector",
                "XVector",
                "YVector",
                "ZVector",
            ]
            .into_iter()
            .find(|m| self.keyword(m))?;
            self.code.push(Op::Member(member));
            if self.code.len() > 128 {
                return None;
            }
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
            if min <= 4 && self.eat("..") {
                self.expr(4, depth + 1)?;
                self.code.push(Op::Concat);
                continue;
            }
            let Some(&op) = self.rest.as_bytes().first() else {
                break;
            };
            let priority = match op {
                b'+' | b'-' => 5,
                b'*' | b'/' | b'%' => 6,
                b'^' => 8,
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

// Split large powers into normal factors so a tiny input can still be
// scaled up, or a large input down, without overflowing the factor itself.
fn scale_exponent(mut x: f64, exponent: f64) -> f64 {
    let mut n = (exponent as i32).clamp(-2200, 2200);
    while n > 1023 {
        x *= 2f64.powi(1023);
        n -= 1023;
    }
    while n < -1022 {
        x *= 2f64.powi(-969);
        n += 969;
    }
    x * 2f64.powi(n)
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
            _ => self.run(params)?.number(),
        }
    }

    pub(super) fn boolean(&self, params: Option<&mlua::Table>) -> Option<bool> {
        match self.run(params)? { Scalar::Bool(v) => Some(v), _ => None }
    }

    pub(super) fn text_index(&self, params: Option<&mlua::Table>, names: &std::collections::HashMap<String,usize>) -> Option<usize> {
        let lookup = |v:&[u8]| names.get(std::str::from_utf8(v).ok()?).copied();
        match self.run(params)? {
            Scalar::Text(v) => lookup(v),
            Scalar::Joined(v) => lookup(&v),
            Scalar::RuntimeText(v) => lookup(&v.as_bytes()),
            _ => None,
        }
    }

    fn run(&self, params: Option<&mlua::Table>) -> Option<Scalar<'_>> {
        use Scalar::*;
        let mut stack = [const { Nil }; 64];
        let mut n: usize = 0;
        let mut pc = 0;
        let mut text_budget = 16_384usize;
        while let Some(op) = self.0.get(pc) {
            pc += 1;
            let value = match op {
                Op::Local(slot) => stack[*slot].clone(),
                Op::Tuple(v) => Components(*v),
                Op::Construct(kind, rgb) => {
                    n -= kind.len();
                    let mut v = [0.; 3];
                    for i in 0..kind.len() {
                        let x = stack[n + i].number()?;
                        v[i] = (if *rgb { x / 255. } else { x }) as f32;
                    }
                    Components(Tuple(*kind, v))
                }
                Op::Member(key) => {
                    n -= 1;
                    match &stack[n] {
                        Components(v) => v.member(key)?,
                        Frame(f) => f.member(key)?,
                        _ => return None,
                    }
                }
                Op::Frame(ctor, count) => {
                    n -= count;
                    Frame(FrameData::construct(*ctor, &stack[n..n + count])?)
                }
                Op::Binary(op) if matches!(stack[n - 2], Frame(_)) => {
                    n -= 2;
                    let Frame(f) = &stack[n] else { return None };
                    f.binary(*op, &stack[n + 1])?
                }
                Op::Neg if matches!(stack[n - 1], Components(_)) => {
                    n -= 1;
                    let Components(Tuple(kind, v)) = stack[n] else {
                        return None;
                    };
                    if kind == Kind::Color {
                        return None;
                    }
                    Components(Tuple(kind, v.map(|x| -x)))
                }
                Op::Binary(op)
                    if matches!(stack[n - 2], Components(_))
                        || matches!(stack[n - 1], Components(_)) =>
                {
                    n -= 2;
                    Components(Tuple::binary(&stack[n], &stack[n + 1], *op)?)
                }
                Op::Return => return Some(std::mem::replace(&mut stack[n-1],Nil)),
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
                Op::Concat => {
                    n -= 2;
                    let a = &stack[n];
                    let b = &stack[n + 1];
                    let length = a.text_len()?.checked_add(b.text_len()?)?;
                    text_budget = text_budget.checked_sub(length)?;
                    let mut bytes = Vec::with_capacity(length);
                    a.append_to(&mut bytes);
                    b.append_to(&mut bytes);
                    Joined(Rc::new(bytes))
                }
                Op::Param(key, default) => {
                    let param = match params {
                        Some(p) => p.raw_get::<Value>(key.as_str()).ok()?,
                        None => Value::Nil,
                    };
                    match param {
                        Value::Boolean(v) => Bool(v),
                        Value::String(v) => RuntimeText(v),
                        Value::Vector(v) => Components(Tuple(Kind::V3, [v.x(), v.y(), v.z()])),
                        Value::UserData(v) => {
                            use crate::rust_host::numeric::{Color3, Vector2};
                            if let Ok(t) = v.borrow::<Vector2>() {
                                Components(Tuple(Kind::V2, [t.x as f32, t.y as f32, 0.]))
                            } else if cframe::is_cframe(&v) {
                                Frame(FrameData::from_frame(cframe::userdata_value(&v).ok()?)?)
                            } else {
                                let t = v.borrow::<Color3>().ok()?;
                                Components(Tuple(Kind::Color, [t.r as f32, t.g as f32, t.b as f32]))
                            }
                        }
                        Value::Integer(v) => Num(v as f64),
                        Value::Number(v) if v.is_finite() => Num(v),
                        Value::Nil => match default {
                            Json::String(s) => Text(s.as_bytes()),
                            Json::Bool(b) => Bool(*b),
                            Json::Object(_) if default.get("$cframe").is_some() => {
                                Frame(FrameData::from_frame(
                                    crate::rust_host::movement::cframe_from_json_lenient(default)
                                        .ok()?,
                                )?)
                            }
                            Json::Object(_) => Components(Tuple::decode(default)?),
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
            if let Components(Tuple(_, v)) = &value {
                if !v.iter().all(|x| x.is_finite()) {
                    return None;
                }
            }
            *stack.get_mut(n)? = value;
            n += 1;
        }
        Some(std::mem::replace(&mut stack[n-1],Nil))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    V2,
    V3,
    Color,
}
impl Kind {
    fn len(self) -> usize {
        if self == Kind::V2 {
            2
        } else {
            3
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Tuple(Kind, [f32; 3]);
impl Tuple {
    fn decode(value: &Json) -> Option<Self> {
        let (tag, data) = value.as_object()?.iter().next()?;
        let kind = match tag.as_str() {
            "$vector2" => Kind::V2,
            "$vector3" => Kind::V3,
            "$color3" => Kind::Color,
            _ => return None,
        };
        let data = data.as_array()?;
        if data.len() != kind.len() {
            return None;
        }
        let mut v = [0.; 3];
        for (i, x) in data.iter().enumerate() {
            v[i] = x.as_f64()? as f32;
        }
        Some(Self(kind, v))
    }
    fn member(self, key: &str) -> Option<Scalar<'static>> {
        let Self(kind, v) = self;
        if kind != Kind::Color && matches!(key, "Magnitude" | "Unit") {
            let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if !length.is_finite() {
                return None;
            }
            if key == "Magnitude" {
                return Some(Scalar::Num(length as f64));
            }
            return Some(Scalar::Components(Self(kind, v.map(|x| x / length))));
        }
        let keys = if kind == Kind::Color {
            ["R", "G", "B"]
        } else {
            ["X", "Y", "Z"]
        };
        let index = keys[..kind.len()].iter().position(|&k| k == key)?;
        Some(Scalar::Num(v[index] as f64))
    }
    fn binary(a: &Scalar, b: &Scalar, op: u8) -> Option<Self> {
        use Scalar::*;
        let (kind, left, right) = match (a, b) {
            (Components(Self(k, a)), Components(Self(l, b))) if k == l => (*k, *a, *b),
            (Components(Self(k, a)), Num(b)) if matches!(op, b'*' | b'/') => {
                (*k, *a, [*b as f32; 3])
            }
            (Num(a), Components(Self(k, b))) if op == b'*' => (*k, [*a as f32; 3], *b),
            _ => return None,
        };
        if kind == Kind::Color {
            return None;
        }
        let mut v = [0.; 3];
        for i in 0..kind.len() {
            let (x, y) = (left[i], right[i]);
            v[i] = match op {
                b'+' => x + y,
                b'-' => x - y,
                b'*' => x * y,
                b'/' => x / y,
                _ => return None,
            };
        }
        Some(Self(kind, v))
    }
}

#[derive(Clone, Copy)]
enum FrameCtor {
    New,
    Angles,
    Orientation,
}

// Keep only float components, not the wire JSON carried by CFrameValue.
#[derive(Clone, Copy, PartialEq)]
struct FrameData([f32; 3], [f32; 9]);
impl FrameData {
    fn from_frame(f: CFrameValue) -> Option<Self> {
        let data = Self(f.position.map(|v| v as f32), f.rotation.map(|v| v as f32));
        (f.rotation_known && data.0.iter().chain(&data.1).all(|v| v.is_finite())).then_some(data)
    }
    fn value(&self) -> CFrameValue {
        CFrameValue::new(self.0.map(f64::from), self.1.map(f64::from))
    }
    fn construct(ctor: FrameCtor, args: &[Scalar]) -> Option<Self> {
        let vector = |a: &Scalar| match a {
            Scalar::Components(Tuple(Kind::V3, v)) => Some(*v),
            _ => None,
        };
        let mut numbers = [0.; 12];
        if args.len() >= 3 {
            for (s, n) in args.iter().zip(&mut numbers) {
                *n = s.number()? as f32;
            }
        }
        let pos = [numbers[0], numbers[1], numbers[2]].map(f64::from);
        let frame = match ctor {
            FrameCtor::New => match args {
                [a] => CFrameValue::new(vector(a)?.map(f64::from), cframe::IDENTITY_ROT),
                [a, b] => CFrameValue::new(
                    vector(a)?.map(f64::from),
                    cframe::g3d_look_at(vector(a)?, vector(b)?),
                ),
                _ => CFrameValue::new(
                    pos,
                    match args.len() {
                        0 | 3 => cframe::IDENTITY_ROT,
                        7 => cframe::quat_matrix_new(numbers[3..7].try_into().ok()?),
                        12 => std::array::from_fn(|i| numbers[i + 3] as f64),
                        _ => return None,
                    },
                ),
            },
            _ => cframe::euler(
                pos[0],
                pos[1],
                pos[2],
                matches!(ctor, FrameCtor::Orientation),
            )
            .ok()?,
        };
        Self::from_frame(frame)
    }
    fn member(&self, key: &str) -> Option<Scalar<'static>> {
        use Scalar::*;
        let v = match key {
            "X" | "Y" | "Z" => {
                return Some(Num(self.0[(key.as_bytes()[0] - b'X') as usize] as f64))
            }
            "Rotation" => return Some(Frame(Self([0.; 3], self.1))),
            "Position" => self.0,
            "RightVector" | "XVector" => [self.1[0], self.1[3], self.1[6]],
            "UpVector" | "YVector" => [self.1[1], self.1[4], self.1[7]],
            "ZVector" => [self.1[2], self.1[5], self.1[8]],
            "LookVector" => [-self.1[2], -self.1[5], -self.1[8]],
            _ => return None,
        };
        Some(Components(Tuple(Kind::V3, v)))
    }
    fn binary(&self, op: u8, rhs: &Scalar) -> Option<Scalar<'static>> {
        use Scalar::*;
        match (op, rhs) {
            (b'*', Frame(b)) => Some(Frame(Self::from_frame(cframe::compose_roblox(
                &self.value(),
                &b.value(),
            ))?)),
            (b'*', Components(Tuple(Kind::V3, v))) => {
                let point = CFrameValue::new(v.map(f64::from), cframe::IDENTITY_ROT);
                let pos = cframe::compose_roblox(&self.value(), &point).position;
                Some(Components(Tuple(Kind::V3, pos.map(|n| n as f32))))
            }
            (b'+' | b'-', Components(Tuple(Kind::V3, v))) => {
                let p = std::array::from_fn(|i| {
                    if op == b'+' {
                        self.0[i] + v[i]
                    } else {
                        self.0[i] - v[i]
                    }
                });
                p.iter()
                    .all(|n| n.is_finite())
                    .then_some(Frame(Self(p, self.1)))
            }
            _ => None,
        }
    }
}

#[derive(Clone)]
enum Scalar<'a> {
    Frame(FrameData),
    Components(Tuple),
    Nil,
    Bool(bool),
    Num(f64),
    Text(&'a [u8]),
    RuntimeText(mlua::LuaString),
    Joined(Rc<Vec<u8>>),
}
impl Scalar<'_> {
    fn text_len(&self) -> Option<usize> {
        match self {
            Self::Text(v) => Some(v.len()),
            Self::RuntimeText(v) => Some(v.as_bytes().len()),
            Self::Joined(v) => Some(v.len()),
            _ => None,
        }
    }
    fn append_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::Text(v) => out.extend_from_slice(v),
            Self::RuntimeText(v) => out.extend_from_slice(&v.as_bytes()),
            Self::Joined(v) => out.extend_from_slice(v),
            _ => unreachable!(),
        }
    }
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
            (Frame(a), Frame(b)) => a == b,
            (Components(a), Components(b)) => a == b,
            (Bool(a), Bool(b)) => a == b,
            (Num(a), Num(b)) => a == b,
            (Text(a), Text(b)) => a == b,
            (Joined(a), Joined(b)) => a == b,
            (Joined(a), Text(b)) | (Text(b), Joined(a)) => a.as_slice() == *b,
            (Joined(a), RuntimeText(b)) | (RuntimeText(b), Joined(a)) => {
                a.as_slice() == b.as_bytes().as_ref()
            }
            (RuntimeText(a), RuntimeText(b)) => a == b,
            (Text(a), RuntimeText(b)) | (RuntimeText(b), Text(a)) => *a == b.as_bytes().as_ref(),
            _ => false,
        }
    }
}

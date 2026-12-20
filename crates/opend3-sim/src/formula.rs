//! Safe, zero-dependency recursive-descent evaluator for SNO `Power` formula strings
//! (e.g. `SF_4 + 0.5`, `max(1.0, SF_0 * 1.25)`, `Rune == 2 ? SF_1 : SF_0`).
//!
//! Both entry points bound expression nesting. `eval_formula` tolerates missing inputs
//! and some invalid math, while `eval_static_formula` rejects either.

const MAX_DEPTH: usize = 48;

#[derive(Clone, Debug, Default)]
pub struct FormulaEnv {
    pub sf: [f32; 20],
    pub level: f32,
    pub weapon_dps: f32,
    pub main_stat: f32,
    pub rune: f32,
    pub dmg_weapon_min: f32,
    pub dmg_weapon_delta: f32,
    pub attack_speed: f32,
}

impl FormulaEnv {
    pub fn resolve(&self, ident: &str) -> f32 {
        let low = ident.to_ascii_lowercase();
        if let Some(rest) = low.strip_prefix("sf_") {
            if let Ok(idx) = rest.parse::<usize>() {
                if idx < self.sf.len() {
                    return self.sf[idx];
                }
            }
            return 0.0;
        }
        match low.as_str() {
            "level" | "slevel" | "ilevel" | "herolevel" => self.level,
            "weapondps" | "weapon_dps" | "dps" => self.weapon_dps,
            "mainstat" | "main_stat" | "primarystat" | "strength" | "dexterity"
            | "intelligence" => self.main_stat,
            "rune" | "runerank" | "rune_index" => self.rune,
            "damage_weapon_min" | "dmg_min" => self.dmg_weapon_min,
            "damage_weapon_delta" | "dmg_delta" => self.dmg_weapon_delta,
            "damage_weapon_average" => self.dmg_weapon_min + self.dmg_weapon_delta * 0.5,
            "attack_speed" | "aps" => self.attack_speed,
            "pi" => std::f32::consts::PI,
            "true" => 1.0,
            "false" => 0.0,
            _ => 0.0,
        }
    }
}

/// Evaluate a formula string against `env`, returning `None` if empty, syntactically invalid,
/// or producing a non-finite result.
pub fn eval_formula(src: &str, env: &FormulaEnv) -> Option<f32> {
    evaluate(src, false, &|ident| Some(env.resolve(ident)))
}

/// Evaluate using only `Rune_A` through `Rune_E` (0 = none, 1..=5 = A..=E)
/// and decimal `SF_<index>` references. All branches must resolve to finite values,
/// including unselected branches. Rejects divisors below 1e-7 in magnitude, more
/// than eight arguments and `pow` exponents outside -16..=16. The caller bounds
/// recursion across SF references.
pub fn eval_static_formula(
    src: &str,
    rune: u8,
    lookup: impl Fn(u32) -> Option<f32>,
) -> Option<f32> {
    if rune > 5 {
        return None;
    }
    evaluate(src, true, &|ident| {
        if let Some(index) = ident.strip_prefix("SF_") {
            return lookup(index.parse().ok()?);
        }
        match ident.strip_prefix("Rune_")?.as_bytes() {
            [letter @ b'A'..=b'E'] => Some(if rune == *letter - b'A' + 1 { 1.0 } else { 0.0 }),
            _ => None,
        }
    })
}

fn evaluate(src: &str, strict: bool, resolve: &dyn Fn(&str) -> Option<f32>) -> Option<f32> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut p = Parser {
        bytes: trimmed.as_bytes(),
        src: trimmed,
        pos: 0,
        depth: 0,
        strict,
        resolve,
    };
    let val = p.parse_ternary()?;
    p.skip_ws();
    if p.pos != p.bytes.len() || !val.is_finite() {
        return None;
    }
    Some(val)
}

/// Evaluate a `Power` formula into a sensible weapon-damage multiplier near `fallback`,
/// ensuring malformed/non-damage formulas (like range or duration tags) gracefully keep gameplay balanced.
pub fn eval_power_damage_mult(formula: &str, env: &FormulaEnv, fallback: f32) -> f32 {
    let Some(raw) = eval_formula(formula, env) else {
        return fallback;
    };
    if raw <= 0.0 {
        return fallback;
    }
    // Many D3 Power formulas yield weapon-damage multipliers in 0.3..12.0, while some are raw
    // percentages (e.g. 220.0 -> 2.20). Normalize cleanly and blend gently with `fallback`.
    let norm = if raw > 25.0 && raw <= 5000.0 {
        raw * 0.01
    } else {
        raw
    };
    if !(0.25..=12.0).contains(&norm) {
        return fallback;
    }
    // Keep 60% fallback + 40% formula-derived multiplier so starter balance stays responsive
    // while real formula edits & SF_*/Rune/Level changes measurably affect output.
    (fallback * 0.60 + norm.clamp(0.45, 4.5) * 0.40).clamp(0.45, 4.8)
}

struct Parser<'a> {
    bytes: &'a [u8],
    src: &'a str,
    pos: usize,
    depth: usize,
    strict: bool,
    resolve: &'a dyn Fn(&str) -> Option<f32>,
}

impl<'a> Parser<'a> {
    // A comparison, conditional or min/max could otherwise mask a non-finite value.
    fn checked(&self, value: f32) -> Option<f32> {
        (!self.strict || value.is_finite()).then_some(value)
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn eat(&mut self, ch: u8) -> bool {
        self.skip_ws();
        if self.peek() == Some(ch) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat2(&mut self, a: u8, b: u8) -> bool {
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&a) && self.bytes.get(self.pos + 1) == Some(&b) {
            self.pos += 2;
            true
        } else {
            false
        }
    }

    fn enter(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        Some(())
    }

    fn parse_ternary(&mut self) -> Option<f32> {
        self.enter()?;
        let cond = self.parse_or();
        let res = if let Some(c) = cond {
            if self.eat(b'?') {
                let t = self.parse_ternary()?;
                if !self.eat(b':') {
                    self.depth -= 1;
                    return None;
                }
                let f = self.parse_ternary()?;
                Some(if c.abs() > 1e-6 { t } else { f })
            } else {
                Some(c)
            }
        } else {
            None
        };
        self.depth -= 1;
        res
    }

    fn parse_or(&mut self) -> Option<f32> {
        let mut lhs = self.parse_and()?;
        while self.eat2(b'|', b'|') {
            let rhs = self.parse_and()?;
            lhs = if lhs.abs() > 1e-6 || rhs.abs() > 1e-6 {
                1.0
            } else {
                0.0
            };
        }
        Some(lhs)
    }

    fn parse_and(&mut self) -> Option<f32> {
        let mut lhs = self.parse_cmp()?;
        while self.eat2(b'&', b'&') {
            let rhs = self.parse_cmp()?;
            lhs = if lhs.abs() > 1e-6 && rhs.abs() > 1e-6 {
                1.0
            } else {
                0.0
            };
        }
        Some(lhs)
    }

    fn parse_cmp(&mut self) -> Option<f32> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = if self.eat2(b'=', b'=') {
                0
            } else if self.eat2(b'!', b'=') {
                1
            } else if self.eat2(b'<', b'=') {
                2
            } else if self.eat2(b'>', b'=') {
                3
            } else if self.eat(b'<') {
                4
            } else if self.eat(b'>') {
                5
            } else {
                break;
            };
            let rhs = self.parse_add()?;
            let ok = match op {
                0 => self.checked(lhs - rhs)?.abs() <= 1e-5,
                1 => self.checked(lhs - rhs)?.abs() > 1e-5,
                2 => lhs <= rhs,
                3 => lhs >= rhs,
                4 => lhs < rhs,
                _ => lhs > rhs,
            };
            lhs = if ok { 1.0 } else { 0.0 };
        }
        Some(lhs)
    }

    fn parse_add(&mut self) -> Option<f32> {
        let mut lhs = self.parse_mul()?;
        loop {
            if self.eat(b'+') {
                lhs += self.parse_mul()?;
            } else if self.eat(b'-') {
                lhs -= self.parse_mul()?;
            } else {
                break;
            }
            self.checked(lhs)?;
        }
        Some(lhs)
    }

    fn parse_mul(&mut self) -> Option<f32> {
        let mut lhs = self.parse_unary()?;
        loop {
            self.skip_ws();
            let Some(op @ (b'*' | b'/' | b'%')) = self.peek() else {
                break;
            };
            self.pos += 1;
            let rhs = self.parse_unary()?;
            lhs = match op {
                b'*' => lhs * rhs,
                _ if rhs.abs() < 1e-7 => (!self.strict).then_some(0.0)?,
                b'/' => lhs / rhs,
                _ => lhs % rhs,
            };
            self.checked(lhs)?;
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<f32> {
        self.skip_ws();
        if self.eat(b'-') {
            self.enter()?;
            let v = self.parse_unary().map(|x| -x);
            self.depth -= 1;
            return v;
        }
        if self.eat(b'+') {
            self.enter()?;
            let v = self.parse_unary();
            self.depth -= 1;
            return v;
        }
        if self.eat(b'!') {
            self.enter()?;
            let v = self
                .parse_unary()
                .map(|x| if x.abs() <= 1e-6 { 1.0 } else { 0.0 });
            self.depth -= 1;
            return v;
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Option<f32> {
        self.skip_ws();
        let b = self.peek()?;
        if b == b'(' {
            self.pos += 1;
            let v = self.parse_ternary()?;
            if !self.eat(b')') {
                return None;
            }
            return Some(v);
        }
        if b.is_ascii_digit() || b == b'.' {
            let start = self.pos;
            let mut seen_dot = false;
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    self.pos += 1;
                } else if c == b'.' && !seen_dot {
                    seen_dot = true;
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            let val: f32 = self.src[start..self.pos].parse().ok()?;
            return self.checked(val);
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = self.pos;
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
            {
                self.pos += 1;
            }
            let ident = &self.src[start..self.pos];
            self.skip_ws();
            if self.peek() == Some(b'(') {
                self.pos += 1;
                // The legacy parser allows a ninth argument after eight commas.
                let max_args = if self.strict { 8 } else { 9 };
                let mut args = Vec::new();
                self.skip_ws();
                if self.peek() != Some(b')') {
                    loop {
                        args.push(self.parse_ternary()?);
                        if !self.eat(b',') {
                            break;
                        }
                        if args.len() >= max_args {
                            return None;
                        }
                    }
                }
                if !self.eat(b')') {
                    return None;
                }
                return eval_builtin(&ident.to_ascii_lowercase(), &args, self.strict);
            }
            return self.checked((self.resolve)(ident)?);
        }
        None
    }
}

fn eval_builtin(name: &str, args: &[f32], strict: bool) -> Option<f32> {
    let v = match (name, args) {
        ("min", [first, rest @ ..]) => rest.iter().copied().fold(*first, f32::min),
        ("max", [first, rest @ ..]) => rest.iter().copied().fold(*first, f32::max),
        ("floor", [x]) => x.floor(),
        ("ceil", [x]) => x.ceil(),
        ("round", [x]) => x.round(),
        ("abs", [x]) => x.abs(),
        ("sqrt", [x]) if !strict || *x >= 0.0 => x.max(0.0).sqrt(),
        ("clamp", [x, lo, hi]) if !strict || lo <= hi => x.clamp(*lo, (*hi).max(*lo)),
        ("pow", [a, b]) if !strict || b.abs() <= 16.0 => a.powf(b.clamp(-16.0, 16.0)),
        ("if", [c, t, f]) => {
            if c.abs() > 1e-6 {
                *t
            } else {
                *f
            }
        }
        _ => return None,
    };
    if v.is_finite() {
        Some(v)
    } else {
        (!strict).then_some(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_arithmetic_functions_and_env() {
        let mut env = FormulaEnv {
            level: 12.0,
            weapon_dps: 140.0,
            main_stat: 85.0,
            rune: 2.0,
            dmg_weapon_min: 30.0,
            dmg_weapon_delta: 20.0,
            attack_speed: 1.4,
            ..Default::default()
        };
        env.sf[0] = 1.25;
        env.sf[4] = 2.0;

        assert!((eval_formula("SF_4 + 0.5", &env).unwrap() - 2.5).abs() < 1e-5);
        assert!((eval_formula("2 + 3 * -4", &env).unwrap() + 10.0).abs() < 1e-5);
        assert!((eval_formula("(2 + 3) * 4 / 2", &env).unwrap() - 10.0).abs() < 1e-5);
        assert!(
            (eval_formula("Rune == 2 ? SF_0 * 1.5 : SF_0", &env).unwrap() - 1.875).abs() < 1e-5
        );
        assert!(
            (eval_formula("floor(Level * 0.25) + max(0.5, SF_0)", &env).unwrap() - 4.25).abs()
                < 1e-5
        );
        assert!((eval_formula("clamp(SF_4 * 3, 0.5, 4.0)", &env).unwrap() - 4.0).abs() < 1e-5);
        assert!((eval_formula("ceil(1.2) + abs(-3)", &env).unwrap() - 5.0).abs() < 1e-5);
        assert_eq!(eval_formula("10 / 0", &env), Some(0.0));
        assert!(eval_formula("1 + (2 * 3", &env).is_none());
        let deep = "(".repeat(80) + "1" + &")".repeat(80);
        assert!(eval_formula(&deep, &env).is_none());
        assert_eq!(eval_formula("   ", &env), None);
    }

    #[test]
    fn static_formula_resolves_runes_and_nested_references() {
        let select = "Rune_A ? 1 : Rune_B ? 2 : Rune_C ? 3 : Rune_D ? 4 : Rune_E ? 5 : 0";
        for rune in 0..=5 {
            assert_eq!(
                eval_static_formula(select, rune, |_| None),
                Some(rune as f32)
            );
        }
        assert_eq!(eval_static_formula("1", 6, |_| None), None);

        fn lookup(index: u32) -> Option<f32> {
            let src = match index {
                0 => "SF_42 * 2 + SF_1",
                1 => "Rune_E ? .5e1 : 2",
                42 => "-1.25",
                _ => return None,
            };
            eval_static_formula(src, 5, lookup)
        }
        assert_eq!(eval_static_formula("SF_0", 5, lookup), Some(2.5));
        assert_eq!(eval_static_formula("SF_2 + 1", 5, lookup), None);
        assert_eq!(eval_static_formula("SF_0", 0, |_| Some(0.0)), Some(0.0));
    }

    #[test]
    fn static_formula_validates_builtins_and_arithmetic() {
        let src = "IF(Rune_B && !Rune_A, min(8, pow(2, 3)), sqrt(9)) + 7 % 4";
        assert_eq!(eval_static_formula(src, 2, |_| None), Some(11.0));
        assert_eq!(eval_static_formula(src, 0, |_| None), Some(6.0));
        let src = "clamp(round(-1.75) + abs(-9) / 2, floor(2.1), ceil(2.1))";
        assert_eq!(eval_static_formula(src, 0, |_| None), Some(2.5));
        for src in [
            "sqrt(-1)",
            "clamp(1, 3, 2)",
            "pow(2, 17)",
            "pow(-1, .5)",
            "pow(1e30, 2)",
            "1 / 0 + 1",
            "3 % 0",
            "1 / 1e-8",
            "if(1, 3, 1 / 0)",
            "1 ? 2 : SF_0",
            "min(1, 1e99)",
            "max(1, -1e30 * 1e30)",
            "3e38 + 3e38 > 0",
            "3e38 == -3e38",
        ] {
            assert_eq!(eval_static_formula(src, 0, |_| None), None, "{src}");
        }
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                eval_static_formula("max(1, SF_1)", 0, |_| Some(value)),
                None
            );
        }
    }

    #[test]
    fn static_formula_rejects_unknown_or_malformed_input() {
        for src in [
            "",
            "1.2.3",
            "1e+",
            "1 2",
            "(1 + 2",
            "1 ? 2",
            "1 ^ 2",
            "2 ** 3",
            "π",
            "SF_",
            "SF_1x",
            "SF_1.0",
            "SF_4294967296",
            "Rune",
            "Rune_F",
            "Rune_AA",
            "Level * 0",
            "1 ? 2 : unknown",
            "0 && missing",
            "random(1, 2)",
            "sqrt(1,2)",
            "min()",
        ] {
            assert_eq!(eval_static_formula(src, 0, |_| Some(1.0)), None, "{src}");
        }
        let deep = "-".repeat(MAX_DEPTH) + "1";
        assert_eq!(eval_static_formula(&deep, 0, |_| None), None);
    }

    #[test]
    fn legacy_fallbacks_do_not_apply_to_static_formulas() {
        let env = FormulaEnv::default();
        let nine_args = "max(1,2,3,4,5,6,7,8,9)";
        assert_eq!(eval_formula(nine_args, &env), Some(9.0));
        assert_eq!(eval_static_formula(nine_args, 0, |_| None), None);
        for src in [
            "unknown + 3",
            "SF_99 + 3",
            "1 / 0 + 3",
            "sqrt(-1) + 3",
            "pow(-1, .5) + 3",
        ] {
            assert_eq!(eval_formula(src, &env), Some(3.0), "{src}");
            assert_eq!(eval_static_formula(src, 0, |_| None), None, "{src}");
        }
    }

    #[test]
    fn power_damage_mult_normalizes_and_falls_back() {
        let mut env = FormulaEnv::default();
        env.sf[0] = 2.5;
        let m1 = eval_power_damage_mult("SF_0", &env, 1.0);
        assert!(m1 > 1.4 && m1 < 1.8, "got {m1}");
        let m_pct = eval_power_damage_mult("250", &env, 1.0);
        assert!((m1 - m_pct).abs() < 1e-4);
        assert_eq!(eval_power_damage_mult("bad(((expr", &env, 1.2), 1.2);
    }
}

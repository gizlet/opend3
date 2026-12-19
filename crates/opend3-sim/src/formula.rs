//! Safe, zero-dependency recursive-descent evaluator for SNO `Power` formula strings
//! (e.g. `SF_4 + 0.5`, `max(1.0, SF_0 * 1.25)`, `Rune == 2 ? SF_1 : SF_0`).
//!
//! Never panics on malformed input, bounds recursion depth, and treats division by zero
//! or non-finite intermediate values as `0.0`.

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
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut p = Parser {
        bytes: trimmed.as_bytes(),
        src: trimmed,
        pos: 0,
        depth: 0,
        env,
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
    env: &'a FormulaEnv,
}

impl<'a> Parser<'a> {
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
                0 => (lhs - rhs).abs() <= 1e-5,
                1 => (lhs - rhs).abs() > 1e-5,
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
        }
        Some(lhs)
    }

    fn parse_mul(&mut self) -> Option<f32> {
        let mut lhs = self.parse_unary()?;
        loop {
            if self.eat(b'*') {
                lhs *= self.parse_unary()?;
            } else if self.eat(b'/') {
                let rhs = self.parse_unary()?;
                lhs = if rhs.abs() < 1e-7 { 0.0 } else { lhs / rhs };
            } else if self.eat(b'%') {
                let rhs = self.parse_unary()?;
                lhs = if rhs.abs() < 1e-7 { 0.0 } else { lhs % rhs };
            } else {
                break;
            }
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
            return Some(val);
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
                let mut args = Vec::new();
                self.skip_ws();
                if self.peek() != Some(b')') {
                    loop {
                        args.push(self.parse_ternary()?);
                        if !self.eat(b',') {
                            break;
                        }
                        if args.len() > 8 {
                            return None;
                        }
                    }
                }
                if !self.eat(b')') {
                    return None;
                }
                return eval_builtin(&ident.to_ascii_lowercase(), &args);
            }
            return Some(self.env.resolve(ident));
        }
        None
    }
}

fn eval_builtin(name: &str, args: &[f32]) -> Option<f32> {
    let v = match (name, args) {
        ("min", [first, rest @ ..]) => rest.iter().copied().fold(*first, f32::min),
        ("max", [first, rest @ ..]) => rest.iter().copied().fold(*first, f32::max),
        ("floor", [x]) => x.floor(),
        ("ceil", [x]) => x.ceil(),
        ("round", [x]) => x.round(),
        ("abs", [x]) => x.abs(),
        ("sqrt", [x]) => x.max(0.0).sqrt(),
        ("clamp", [x, lo, hi]) => x.clamp(*lo, (*hi).max(*lo)),
        ("pow", [a, b]) => a.powf(b.clamp(-16.0, 16.0)),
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
        Some(0.0)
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

const MSG_TOO_LONG: &str = "That expression is too long.";
const MSG_EMPTY: &str = "Give an expression to work out.";
const MSG_SYNTAX: &str = "I could not read that expression.";
const MSG_DIV_ZERO: &str = "Division by zero.";
const MSG_NO_REAL: &str = "That has no real answer.";
const MAX_INPUT_CHARS: usize = 500;

pub fn eval(expr: &str) -> Result<String, String> {
    if expr.chars().count() > MAX_INPUT_CHARS {
        return Err(MSG_TOO_LONG.into());
    }
    let normalized: String = expr
        .chars()
        .map(|c| match c {
            '×' => '*',
            '÷' => '/',
            c => c,
        })
        .collect();
    if normalized.trim().is_empty() {
        return Err(MSG_EMPTY.into());
    }
    let mut p = Parser {
        chars: normalized.chars().collect(),
        pos: 0,
    };
    let value = p.parse_expr()?;
    p.skip_ws();
    if p.pos != p.chars.len() {
        return Err(MSG_SYNTAX.into());
    }
    finite(value).map(format_value)
}

fn finite(v: f64) -> Result<f64, String> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(MSG_NO_REAL.into())
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn skip_ws(&mut self) {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut value = self.parse_term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('+') => {
                    self.pos += 1;
                    let rhs = self.parse_term()?;
                    value = finite(value + rhs)?;
                }
                Some('-') => {
                    self.pos += 1;
                    let rhs = self.parse_term()?;
                    value = finite(value - rhs)?;
                }
                _ => break,
            }
        }
        Ok(value)
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut value = self.parse_unary()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    value = finite(value * rhs)?;
                }
                Some('/') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return Err(MSG_DIV_ZERO.into());
                    }
                    value = finite(value / rhs)?;
                }
                Some('%') => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return Err(MSG_DIV_ZERO.into());
                    }
                    value = finite(value % rhs)?;
                }
                _ => break,
            }
        }
        Ok(value)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        self.skip_ws();
        match self.peek() {
            Some('-') => {
                self.pos += 1;
                finite(-self.parse_unary()?)
            }
            Some('+') => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Result<f64, String> {
        let base = self.parse_call()?;
        self.skip_ws();
        if self.peek() == Some('^') {
            self.pos += 1;
            let exp = self.parse_unary()?;
            finite(base.powf(exp))
        } else {
            Ok(base)
        }
    }

    fn parse_call(&mut self) -> Result<f64, String> {
        self.skip_ws();
        let Some(c) = self.peek() else {
            return Err(MSG_SYNTAX.into());
        };
        if c.is_ascii_digit() {
            return self.parse_number();
        }
        if c == '(' {
            self.pos += 1;
            let value = self.parse_expr()?;
            self.skip_ws();
            if self.peek() != Some(')') {
                return Err(MSG_SYNTAX.into());
            }
            self.pos += 1;
            return Ok(value);
        }
        if c.is_ascii_alphabetic() || c == '_' {
            return self.parse_ident_call();
        }
        Err(MSG_SYNTAX.into())
    }

    fn parse_ident_call(&mut self) -> Result<f64, String> {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            self.pos += 1;
        }
        let ident: String = self.chars[start..self.pos].iter().collect();
        self.skip_ws();
        if self.peek() == Some('(') {
            if !is_function(&ident) {
                return Err(format!("Unknown name: {ident}."));
            }
            self.pos += 1;
            let arg = self.parse_expr()?;
            self.skip_ws();
            if self.peek() != Some(')') {
                return Err(MSG_SYNTAX.into());
            }
            self.pos += 1;
            return apply_function(&ident, arg);
        }
        match ident.as_str() {
            "pi" => Ok(std::f64::consts::PI),
            "e" => Ok(std::f64::consts::E),
            _ => Err(format!("Unknown name: {ident}.")),
        }
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') {
            self.pos += 1;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
            } else {
                self.pos = save;
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>().map_err(|_| MSG_SYNTAX.into())
    }
}

fn is_function(name: &str) -> bool {
    matches!(
        name,
        "sqrt" | "abs" | "round" | "floor" | "ceil" | "ln" | "log" | "exp" | "sin" | "cos" | "tan"
    )
}

fn apply_function(name: &str, x: f64) -> Result<f64, String> {
    let value = match name {
        "sqrt" => {
            if x < 0.0 {
                return Err(MSG_NO_REAL.into());
            }
            x.sqrt()
        }
        "abs" => x.abs(),
        "round" => x.round(),
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "ln" => {
            if x <= 0.0 {
                return Err(MSG_NO_REAL.into());
            }
            x.ln()
        }
        "log" => {
            if x <= 0.0 {
                return Err(MSG_NO_REAL.into());
            }
            x.log10()
        }
        "exp" => x.exp(),
        "sin" => x.sin(),
        "cos" => x.cos(),
        "tan" => x.tan(),
        _ => return Err(format!("Unknown name: {name}.")),
    };
    finite(value)
}

fn format_value(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let scientific = format!("{:.11e}", v);
    let (mantissa, exp_text) = scientific.split_once('e').unwrap();
    let exp: i32 = exp_text.parse().unwrap();
    if v.abs() >= 1e15 || v.abs() < 1e-6 {
        return format!("{}e{}", trim_decimal(mantissa), exp);
    }
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if exp >= 0 {
        let point = (exp + 1) as usize;
        if point >= digits.len() {
            let mut out = digits;
            for _ in 0..(point - out.len()) {
                out.push('0');
            }
            out
        } else {
            trim_decimal(&format!("{}.{}", &digits[..point], &digits[point..]))
        }
    } else {
        let zeros = (-exp - 1) as usize;
        trim_decimal(&format!("0.{}{}", "0".repeat(zeros), digits))
    }
}

fn trim_decimal(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(eval("2+3*4").unwrap(), "14");
        assert_eq!(eval("(2+3)*4").unwrap(), "20");
        assert_eq!(eval("2^3^2").unwrap(), "512");
        assert_eq!(eval("-2^2").unwrap(), "-4");
        assert_eq!(eval("7/2").unwrap(), "3.5");
        assert_eq!(eval("1234.5 * 87 / 3").unwrap(), "35800.5");
        assert_eq!(eval("0.1+0.2").unwrap(), "0.3");
        assert_eq!(eval("10 % 3").unwrap(), "1");
        assert_eq!(eval("sqrt(16)").unwrap(), "4");
        assert_eq!(eval("2 × 3 ÷ 4").unwrap(), "1.5");
        assert_eq!(eval("pi").unwrap(), "3.14159265359");
    }

    #[test]
    fn errors_are_plain_and_exact() {
        assert_eq!(eval("1/0").unwrap_err(), MSG_DIV_ZERO);
        assert_eq!(eval("sqrt(-1)").unwrap_err(), MSG_NO_REAL);
        assert_eq!(eval("2+").unwrap_err(), MSG_SYNTAX);
        assert_eq!(eval("foo(2)").unwrap_err(), "Unknown name: foo.");
        assert_eq!(eval(&"1".repeat(501)).unwrap_err(), MSG_TOO_LONG);
    }
}

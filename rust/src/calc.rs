// Calculadora de Spotlight: escribes "12*3+4" y te da el resultado.
// Entiende + - * x / % ^ ( ) y decimales con punto o coma.

pub fn eval(input: &str) -> Option<f64> {
    let s: Vec<char> = input.chars().filter(|c| !c.is_whitespace()).map(|c| if c == ',' { '.' } else if c == 'x' || c == '×' { '*' } else if c == '÷' { '/' } else { c }).collect();
    // que parezca una cuenta: con al menos un numero y una operacion
    if s.is_empty() || !s.iter().any(|c| c.is_ascii_digit()) || !s.iter().any(|c| "+-*/%^(".contains(*c)) {
        return None;
    }
    if !s.iter().all(|c| c.is_ascii_digit() || "+-*/%^().".contains(*c)) {
        return None;
    }
    let mut p = P { s, i: 0 };
    let v = p.expr()?;
    if p.i != p.s.len() || !v.is_finite() {
        return None;
    }
    Some(v)
}

pub fn format(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{:.10}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

struct P {
    s: Vec<char>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(c) = self.peek() {
            if c == '+' || c == '-' {
                self.i += 1;
                let r = self.term()?;
                v = if c == '+' { v + r } else { v - r };
            } else {
                break;
            }
        }
        Some(v)
    }
    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(c) = self.peek() {
            if c == '*' || c == '/' || c == '%' {
                self.i += 1;
                // "50%" al final = 0.5
                if c == '%' && !matches!(self.peek(), Some(d) if d.is_ascii_digit() || d == '(' || d == '.') {
                    v /= 100.0;
                    continue;
                }
                let r = self.power()?;
                v = match c {
                    '*' => v * r,
                    '/' => {
                        if r == 0.0 {
                            return None;
                        }
                        v / r
                    }
                    _ => v % r,
                };
            } else {
                break;
            }
        }
        Some(v)
    }
    fn power(&mut self) -> Option<f64> {
        let b = self.unary()?;
        if self.peek() == Some('^') {
            self.i += 1;
            let e = self.power()?;
            return Some(b.powf(e));
        }
        Some(b)
    }
    fn unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some('-') => {
                self.i += 1;
                Some(-self.unary()?)
            }
            Some('+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.atom(),
        }
    }
    fn atom(&mut self) -> Option<f64> {
        if self.peek() == Some('(') {
            self.i += 1;
            let v = self.expr()?;
            if self.peek() == Some(')') {
                self.i += 1;
            }
            return Some(v);
        }
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || c == '.' {
                self.i += 1;
            } else {
                break;
            }
        }
        if start == self.i {
            return None;
        }
        self.s[start..self.i].iter().collect::<String>().parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cuentas() {
        assert_eq!(eval("2+3*4"), Some(14.0));
        assert_eq!(eval("(2+3)*4"), Some(20.0));
        assert_eq!(eval("2^10"), Some(1024.0));
        assert_eq!(eval("10/4"), Some(2.5));
        assert_eq!(eval("1,5*2"), Some(3.0));
        assert_eq!(eval("200*15%"), Some(30.0));
        assert_eq!(eval("-3+5"), Some(2.0));
        assert_eq!(eval("chrome"), None);
        assert_eq!(eval("42"), None);
        assert_eq!(eval("5/0"), None);
        assert_eq!(format(2.5), "2.5");
        assert_eq!(format(1.0 / 3.0), "0.3333333333");
    }
}

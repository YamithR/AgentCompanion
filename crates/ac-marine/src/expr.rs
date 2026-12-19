//! Evaluador de expresiones aritméticas para los campos numéricos (`40000+10000`, `(2+3)*1,5`).
//!
//! Gramática: `expr = term (('+'|'-') term)*`, `term = unary (('*'|'/') unary)*`,
//! `unary = ('-'|'+') unary | primary`, `primary = número | '(' expr ')'`. Se admiten comas como separador
//! decimal y espacios. No hay funciones ni variables: solo dígitos, `.`, `+ - * /` y paréntesis.

/// Longitud máxima de una expresión. Acota la recursión del analizador.
const MAX_LEN: usize = 256;

/// Evalúa `input`. Devuelve `None` si está vacío, tiene caracteres no admitidos, es mal formada o el
/// resultado no es finito (división por cero incluida).
pub fn evaluate(input: &str) -> Option<f64> {
    let normalized: String = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == ',' { '.' } else { c })
        .collect();
    if normalized.is_empty() || normalized.len() > MAX_LEN {
        return None;
    }
    if !normalized
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | '*' | '/' | '(' | ')'))
    {
        return None;
    }
    let mut p = Parser {
        bytes: normalized.as_bytes(),
        pos: 0,
    };
    let value = p.expr()?;
    if p.pos != p.bytes.len() {
        return None;
    }
    value.is_finite().then_some(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expr(&mut self) -> Option<f64> {
        let mut value = self.term()?;
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.pos += 1;
            let rhs = self.term()?;
            value = if op == b'+' { value + rhs } else { value - rhs };
        }
        value.is_finite().then_some(value)
    }

    fn term(&mut self) -> Option<f64> {
        let mut value = self.unary()?;
        while let Some(op @ (b'*' | b'/')) = self.peek() {
            self.pos += 1;
            let rhs = self.unary()?;
            value = if op == b'*' { value * rhs } else { value / rhs };
            if !value.is_finite() {
                return None;
            }
        }
        Some(value)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                Some(-self.unary()?)
            }
            Some(b'+') => {
                self.pos += 1;
                self.unary()
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Option<f64> {
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let value = self.expr()?;
            if self.peek() != Some(b')') {
                return None;
            }
            self.pos += 1;
            return Some(value);
        }
        let start = self.pos;
        let mut digits = false;
        let mut dot = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                digits = true;
                self.pos += 1;
            } else if c == b'.' && !dot {
                dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if !digits {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse::<f64>()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::evaluate;

    #[test]
    fn plain_numbers_and_decimal_comma() {
        assert_eq!(evaluate("22"), Some(22.0));
        assert_eq!(evaluate("22,5"), Some(22.5));
        assert_eq!(evaluate(" 1 500,25 "), Some(1500.25));
        assert_eq!(evaluate(".5"), Some(0.5));
        assert_eq!(evaluate("5."), Some(5.0));
    }

    #[test]
    fn operators_precedence_and_parentheses() {
        assert_eq!(evaluate("40000+10000"), Some(50000.0));
        assert_eq!(evaluate("2+3*4"), Some(14.0));
        assert_eq!(evaluate("(2+3)*4"), Some(20.0));
        assert_eq!(evaluate("100/4/5"), Some(5.0));
        assert_eq!(evaluate("-5+2"), Some(-3.0));
        assert_eq!(evaluate("--3"), Some(3.0));
        assert_eq!(evaluate("2*-3"), Some(-6.0));
    }

    #[test]
    fn rejects_invalid_input() {
        for bad in [
            "", "   ", "abc", "2*", "(2+3", "2+3)", "1.2.3", "1/0", "2^3", "1e5", "+", "()",
        ] {
            assert_eq!(evaluate(bad), None, "{bad:?}");
        }
        assert_eq!(evaluate(&"1+".repeat(200)), None, "longitud máxima");
    }
}

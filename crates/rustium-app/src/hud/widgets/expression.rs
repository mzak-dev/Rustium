//! Arithmetic typed into a number field: `2+3*2`, `(1+2)/4`, `-3.5`, `1e3`.

/// Evaluates `text` (`+ - * /`, parentheses, unary minus). `None` when it is not a finite number.
pub(crate) fn evaluate(text: &str) -> Option<f64> {
    let mut parser = Parser {
        chars: text.trim().chars().filter(|c| !c.is_whitespace()).collect(),
        at: 0,
    };
    let value = parser.sum()?;
    (parser.at == parser.chars.len() && value.is_finite()).then_some(value)
}

struct Parser {
    chars: Vec<char>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(op @ ('+' | '-')) = self.peek() {
            self.at += 1;
            let rhs = self.product()?;
            value = if op == '+' { value + rhs } else { value - rhs };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.unary()?;
        while let Some(op @ ('*' | '/')) = self.peek() {
            self.at += 1;
            let rhs = self.unary()?;
            value = if op == '*' { value * rhs } else { value / rhs };
        }
        Some(value)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek()? {
            '-' => {
                self.at += 1;
                self.unary().map(|v| -v)
            }
            '+' => {
                self.at += 1;
                self.unary()
            }
            '(' => {
                self.at += 1;
                let value = self.sum()?;
                (self.peek()? == ')').then(|| self.at += 1)?;
                Some(value)
            }
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.at;
        while let Some(c) = self.peek() {
            let exponent_sign =
                matches!(c, '+' | '-') && self.at > start && matches!(self.chars[self.at - 1], 'e' | 'E');
            if c.is_ascii_digit() || c == '.' || c == ',' || c == 'e' || c == 'E' || exponent_sign {
                self.at += 1;
            } else {
                break;
            }
        }
        let text: String = self.chars[start..self.at]
            .iter()
            .map(|&c| if c == ',' { '.' } else { c })
            .collect();
        text.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::evaluate;

    #[test]
    fn precedence_and_parentheses() {
        assert_eq!(evaluate("2+3*2"), Some(8.0));
        assert_eq!(evaluate("(2+3)*2"), Some(10.0));
        assert_eq!(evaluate(" -3.5 "), Some(-3.5));
        assert_eq!(evaluate("1e3"), Some(1000.0));
        assert_eq!(evaluate("2,5*2"), Some(5.0));
        assert_eq!(evaluate("--4"), Some(4.0));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(evaluate(""), None);
        assert_eq!(evaluate("2+"), None);
        assert_eq!(evaluate("(2"), None);
        assert_eq!(evaluate("abc"), None);
        assert_eq!(evaluate("1/0"), None);
    }
}

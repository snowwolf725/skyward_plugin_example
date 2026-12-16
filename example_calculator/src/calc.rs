//! The calculator itself: a small expression state machine with no
//! drawing in it, so it can be unit-tested on the host.
//!
//! Operators follow the usual precedence — multiplication and division
//! before addition and subtraction (`2 + 3 × 4 =` is 14, not 20) — and
//! operators of equal precedence associate left to right
//! (`20 ÷ 5 ÷ 2 =` is 2). The whole expression is kept until `=` is
//! pressed, and shown on the small line above the display as it is typed.

/// One of the four arithmetic operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl Op {
    pub fn symbol(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Subtract => "−",
            Op::Multiply => "×",
            Op::Divide => "÷",
        }
    }

    /// `None` for division by zero or a result too large to show.
    fn apply(self, lhs: f64, rhs: f64) -> Option<f64> {
        if self == Op::Divide && rhs == 0.0 {
            return None;
        }
        let value = match self {
            Op::Add => lhs + rhs,
            Op::Subtract => lhs - rhs,
            Op::Multiply => lhs * rhs,
            Op::Divide => lhs / rhs,
        };
        value.is_finite().then_some(value)
    }
}

/// What a button press asks the calculator to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Digit(u8),
    Dot,
    Op(Op),
    Equals,
    Clear,
    Backspace,
    Percent,
    Negate,
}

/// The most digits one typed number may hold, sign and point aside.
const MAX_DIGITS: usize = 15;

#[derive(Clone, Debug)]
pub struct Calculator {
    /// The number being typed, the last committed number, or the latest
    /// result, as text.
    entry: String,
    /// Operands already committed by an operator press, in order.
    numbers: Vec<f64>,
    /// Operators between `numbers`, plus a trailing one waiting for its
    /// right-hand side. `ops.len()` is either `numbers.len() - 1` (while
    /// typing the next operand) or `numbers.len()` (right after an
    /// operator press).
    ops: Vec<Op>,
    /// Whether `entry` is being typed (as opposed to showing a result or
    /// the last committed operand).
    entering: bool,
    /// Set right after `=`, so the next digit starts a fresh sum while the
    /// next operator continues from the result.
    just_evaluated: bool,
    /// The last operator and right-hand side of the last `=`, so pressing
    /// `=` again repeats that step on the result.
    last: Option<(Op, f64)>,
    /// The expression so far, for the small line above the display.
    expression: String,
    error: bool,
}

impl Default for Calculator {
    fn default() -> Self {
        Self::new()
    }
}

impl Calculator {
    pub fn new() -> Self {
        Calculator {
            entry: "0".into(),
            numbers: Vec::new(),
            ops: Vec::new(),
            entering: false,
            just_evaluated: false,
            last: None,
            expression: String::new(),
            error: false,
        }
    }

    /// The big number on the display, with thousands separators.
    pub fn display(&self) -> String {
        if self.error {
            "錯誤".into()
        } else {
            group(&self.entry)
        }
    }

    /// The small line above the display: the expression being built, or
    /// why it stopped.
    pub fn expression(&self) -> &str {
        if self.error {
            "無法完成運算"
        } else {
            &self.expression
        }
    }

    pub fn press(&mut self, key: Key) {
        match key {
            Key::Clear => *self = Self::new(),
            Key::Digit(digit) => self.digit(digit),
            Key::Dot => self.dot(),
            Key::Op(op) => self.operator(op),
            Key::Equals => self.equals(),
            Key::Backspace => self.backspace(),
            Key::Percent => self.percent(),
            Key::Negate => self.negate(),
        }
    }

    fn value(&self) -> f64 {
        self.entry.parse().unwrap_or(0.0)
    }

    /// The expression line for the committed tokens, plus the number
    /// being typed when there is one.
    fn refresh_expression(&mut self) {
        let mut parts: Vec<String> = Vec::new();
        for (i, number) in self.numbers.iter().enumerate() {
            parts.push(format_number(*number));
            if let Some(op) = self.ops.get(i) {
                parts.push(op.symbol().to_string());
            }
        }
        if self.entering && !self.numbers.is_empty() {
            parts.push(self.entry.clone());
        }
        self.expression = parts.join(" ");
    }

    /// Start typing a new number after `=`, after an error, or when the
    /// display is showing a committed operand rather than typed input.
    fn start_entry(&mut self) {
        if self.error || self.just_evaluated {
            *self = Self::new();
        }
        if !self.entering {
            self.entry = "0".into();
            self.entering = true;
        }
    }

    fn digit(&mut self, digit: u8) {
        self.start_entry();
        if self.entry.bytes().filter(|b| b.is_ascii_digit()).count() >= MAX_DIGITS {
            return;
        }
        if self.entry == "0" {
            self.entry = digit.to_string();
        } else if self.entry == "-0" {
            self.entry = format!("-{digit}");
        } else {
            self.entry.push(char::from(b'0' + digit));
        }
        self.refresh_expression();
    }

    fn dot(&mut self) {
        self.start_entry();
        if !self.entry.contains('.') {
            self.entry.push('.');
        }
        self.refresh_expression();
    }

    fn operator(&mut self, op: Op) {
        if self.error {
            return;
        }
        if self.just_evaluated {
            // Continue from the result as the first operand.
            self.numbers = vec![self.value()];
            self.ops = vec![op];
            self.just_evaluated = false;
        } else if self.entering || self.numbers.is_empty() {
            // Commit the typed (or initial) number and wait for the next.
            self.numbers.push(self.value());
            self.ops.push(op);
        } else {
            // An operator right after an operator changes it
            // (`2 + − 3` subtracts).
            *self.ops.last_mut().expect("a trailing operator") = op;
        }
        self.entering = false;
        self.last = None;
        self.entry = format_number(*self.numbers.last().expect("an operand"));
        self.refresh_expression();
    }

    fn equals(&mut self) {
        if self.error {
            return;
        }
        if self.ops.is_empty() {
            if self.just_evaluated && self.last.is_some() {
                // Pressing `=` again repeats the last step on the result.
                let (op, rhs) = self.last.unwrap();
                let lhs = self.value();
                let Some(result) = op.apply(lhs, rhs) else {
                    return self.fail();
                };
                self.expression =
                    format!("{} {} {} =", format_number(lhs), op.symbol(), format_number(rhs));
                self.entry = format_number(result);
                return;
            }
            self.expression = format!("{} =", format_number(self.value()));
            self.just_evaluated = true;
            self.entering = false;
            return;
        }

        // Finish the expression: the typed number is the last operand, or
        // — right after an operator — the last operand is used again, so
        // `5 + =` is 10 and `2 + 3 × =` is 2 + 3 × 3.
        let mut numbers = self.numbers.clone();
        if self.entering {
            numbers.push(self.value());
        } else {
            numbers.push(*numbers.last().expect("an operand"));
        }
        let ops = self.ops.clone();
        let Some(result) = evaluate(&numbers, &ops) else {
            return self.fail();
        };

        let mut parts: Vec<String> = Vec::new();
        for (i, number) in numbers.iter().enumerate() {
            parts.push(format_number(*number));
            if let Some(op) = ops.get(i) {
                parts.push(op.symbol().to_string());
            }
        }
        parts.push("=".into());
        self.expression = parts.join(" ");
        self.entry = format_number(result);
        self.last = Some((*ops.last().expect("an operator"), *numbers.last().expect("an operand")));
        self.numbers.clear();
        self.ops.clear();
        self.entering = false;
        self.just_evaluated = true;
    }

    fn backspace(&mut self) {
        if self.error {
            *self = Self::new();
            return;
        }
        if !self.entering && !self.just_evaluated {
            // Right after an operator, backspace takes the operator back
            // and makes its left-hand operand editable again.
            if self.ops.pop().is_some() {
                let number = self.numbers.pop().expect("an operand");
                self.entry = format_number(number);
                self.entering = true;
                self.refresh_expression();
            }
            return;
        }
        // Editing a result turns it back into typed input.
        self.entering = true;
        self.just_evaluated = false;
        self.last = None;
        self.entry.pop();
        if self.entry.is_empty() || self.entry == "-" {
            self.entry = "0".into();
        }
        self.refresh_expression();
    }

    /// Rewrite the current number in place, whether it is being typed, is
    /// the result, or is the last committed operand waiting on an
    /// operator.
    fn rewrite_entry(&mut self, value: f64) {
        self.entry = format_number(value);
        if !self.entering && !self.just_evaluated {
            if let Some(last) = self.numbers.last_mut() {
                *last = value;
            }
        }
        self.just_evaluated = false;
        // A standalone number (a result, or the first operand) becomes
        // editable; a committed operand stays committed, so `=` does not
        // count it twice.
        if self.numbers.is_empty() {
            self.entering = true;
        }
        self.refresh_expression();
    }

    fn percent(&mut self) {
        if self.error {
            return;
        }
        let value = self.value() / 100.0;
        self.rewrite_entry(value);
    }

    fn negate(&mut self) {
        if self.error || self.value() == 0.0 {
            return;
        }
        let value = -self.value();
        self.rewrite_entry(value);
    }

    fn fail(&mut self) {
        self.error = true;
        self.entering = false;
        self.just_evaluated = false;
    }
}

/// Evaluate a whole expression with the usual precedence: collapse every
/// `×` and `÷` left to right first, then the `+` and `−` that remain.
/// `None` for division by zero or a result too large to show.
fn evaluate(numbers: &[f64], ops: &[Op]) -> Option<f64> {
    debug_assert_eq!(numbers.len(), ops.len() + 1);
    let mut terms = vec![numbers[0]];
    let mut add_ops: Vec<Op> = Vec::new();
    for (op, rhs) in ops.iter().zip(&numbers[1..]) {
        match op {
            Op::Multiply | Op::Divide => {
                let lhs = terms.pop().expect("a term");
                terms.push(op.apply(lhs, *rhs)?);
            }
            Op::Add | Op::Subtract => {
                add_ops.push(*op);
                terms.push(*rhs);
            }
        }
    }
    let mut result = terms[0];
    for (op, rhs) in add_ops.iter().zip(&terms[1..]) {
        result = op.apply(result, *rhs)?;
    }
    Some(result)
}

/// A result as display text: no trailing zeros, no `-0`, and scientific
/// notation only where fixed notation would not fit a display.
pub fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "錯誤".into();
    }
    if value == 0.0 {
        return "0".into();
    }
    let magnitude = value.abs();
    if !(1e-9..1e15).contains(&magnitude) {
        let text = format!("{value:.8e}");
        let (mantissa, exponent) = text.split_once('e').unwrap();
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!("{mantissa}e{exponent}");
    }
    let integer_digits = if magnitude >= 1.0 { magnitude.log10().floor() as i32 + 1 } else { 1 };
    let decimals = (12 - integer_digits).clamp(0, 10) as usize;
    let text = format!("{value:.decimals$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".into() } else { text.to_string() }
}

/// Thousands separators for the integer part of a typed or formatted
/// number. Scientific notation and the fractional part are left alone.
fn group(text: &str) -> String {
    if text.contains('e') {
        return text.to_string();
    }
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text),
    };
    let (integer, fraction) = match rest.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (rest, None),
    };
    let mut grouped = String::new();
    for (i, digit) in integer.chars().enumerate() {
        if i > 0 && (integer.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    match fraction {
        Some(fraction) => format!("{sign}{grouped}.{fraction}"),
        None => format!("{sign}{grouped}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(keys: &[Key]) -> Calculator {
        let mut calc = Calculator::new();
        for &key in keys {
            calc.press(key);
        }
        calc
    }

    fn digits(text: &str) -> Vec<Key> {
        text.chars()
            .map(|c| match c {
                '0'..='9' => Key::Digit(c as u8 - b'0'),
                '.' => Key::Dot,
                _ => panic!("not a digit: {c}"),
            })
            .collect()
    }

    fn sum(lhs: &str, op: Op, rhs: &str) -> Calculator {
        let mut keys = digits(lhs);
        keys.push(Key::Op(op));
        keys.extend(digits(rhs));
        keys.push(Key::Equals);
        run(&keys)
    }

    #[test]
    fn four_operations() {
        assert_eq!(sum("12", Op::Add, "7").display(), "19");
        assert_eq!(sum("12", Op::Subtract, "7").display(), "5");
        assert_eq!(sum("12", Op::Multiply, "7").display(), "84");
        assert_eq!(sum("12", Op::Divide, "8").display(), "1.5");
        assert_eq!(sum("7", Op::Subtract, "12").display(), "-5");
    }

    #[test]
    fn decimals_do_not_show_float_noise() {
        assert_eq!(sum("0.1", Op::Add, "0.2").display(), "0.3");
        assert_eq!(sum("1", Op::Divide, "3").display(), "0.3333333333");
    }

    fn expression(text: &str) -> Calculator {
        // "2+3*4=" with ASCII operators, for compact precedence tests.
        let mut keys = Vec::new();
        for c in text.chars() {
            keys.push(match c {
                '0'..='9' => Key::Digit(c as u8 - b'0'),
                '.' => Key::Dot,
                '+' => Key::Op(Op::Add),
                '-' => Key::Op(Op::Subtract),
                '*' => Key::Op(Op::Multiply),
                '/' => Key::Op(Op::Divide),
                '=' => Key::Equals,
                _ => panic!("not a key: {c}"),
            });
        }
        run(&keys)
    }

    #[test]
    fn multiplication_and_division_come_before_addition_and_subtraction() {
        let calc = expression("2+3*4=");
        assert_eq!(calc.display(), "14");
        assert_eq!(calc.expression(), "2 + 3 × 4 =");
        assert_eq!(expression("10-2*3=").display(), "4");
        assert_eq!(expression("2*3+4*5=").display(), "26");
        assert_eq!(expression("20-8/4+1=").display(), "19");
        assert_eq!(expression("1+2+3*4*5=").display(), "63");
    }

    #[test]
    fn equal_precedence_associates_left_to_right() {
        assert_eq!(expression("20/5/2=").display(), "2");
        assert_eq!(expression("10-3-2=").display(), "5");
        assert_eq!(expression("100/10*2=").display(), "20");
    }

    #[test]
    fn expression_line_shows_the_whole_sum_as_it_is_typed() {
        let calc = expression("2+3*");
        assert_eq!(calc.expression(), "2 + 3 ×");
        let calc = expression("2+3*4");
        assert_eq!(calc.expression(), "2 + 3 × 4");
        assert_eq!(calc.display(), "4");
    }

    #[test]
    fn backspace_after_an_operator_takes_it_back() {
        let mut calc = expression("2+3*");
        calc.press(Key::Backspace);
        assert_eq!(calc.expression(), "2 + 3");
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "5");
    }

    #[test]
    fn equals_right_after_an_operator_reuses_the_last_operand() {
        assert_eq!(expression("5+=").display(), "10");
        assert_eq!(expression("2+3*=").display(), "11");
    }

    #[test]
    fn division_by_zero_anywhere_in_the_expression_is_an_error() {
        assert_eq!(expression("2+8/0=").display(), "錯誤");
        assert_eq!(expression("8/0+2=").display(), "錯誤");
    }

    #[test]
    fn percent_and_negate_apply_to_the_number_being_typed() {
        // 200 + 10% = 200.1, and the committed 200 is not counted twice
        // when % is pressed right after the operator.
        let mut calc = expression("200+10");
        calc.press(Key::Percent);
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "200.1");
        let mut calc = expression("200+");
        calc.press(Key::Percent);
        assert_eq!(calc.expression(), "2 +");
        calc.press(Key::Digit(3));
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "5");
        let mut calc = expression("2+3");
        calc.press(Key::Negate);
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "-1");
    }

    #[test]
    fn operator_can_be_changed_before_typing() {
        let mut keys = digits("2");
        keys.push(Key::Op(Op::Add));
        keys.push(Key::Op(Op::Subtract));
        keys.extend(digits("3"));
        keys.push(Key::Equals);
        assert_eq!(run(&keys).display(), "-1");
    }

    #[test]
    fn equals_repeats_the_last_operation() {
        let mut calc = sum("10", Op::Add, "5");
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "20");
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "25");
    }

    #[test]
    fn digit_after_equals_starts_a_new_sum() {
        let mut calc = sum("10", Op::Add, "5");
        calc.press(Key::Digit(3));
        assert_eq!(calc.display(), "3");
        calc.press(Key::Op(Op::Multiply));
        calc.press(Key::Digit(2));
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "6");
    }

    #[test]
    fn operator_after_equals_continues_from_the_result() {
        let mut calc = sum("10", Op::Add, "5");
        calc.press(Key::Op(Op::Divide));
        calc.press(Key::Digit(3));
        calc.press(Key::Equals);
        assert_eq!(calc.display(), "5");
    }

    #[test]
    fn division_by_zero_is_an_error_until_cleared() {
        let mut calc = sum("1", Op::Divide, "0");
        assert_eq!(calc.display(), "錯誤");
        calc.press(Key::Op(Op::Add));
        assert_eq!(calc.display(), "錯誤");
        calc.press(Key::Digit(9));
        assert_eq!(calc.display(), "9");
    }

    #[test]
    fn editing_keys() {
        let mut calc = run(&digits("123"));
        calc.press(Key::Backspace);
        assert_eq!(calc.display(), "12");
        calc.press(Key::Negate);
        assert_eq!(calc.display(), "-12");
        calc.press(Key::Percent);
        assert_eq!(calc.display(), "-0.12");
        calc.press(Key::Clear);
        assert_eq!(calc.display(), "0");
        assert_eq!(calc.expression(), "");
    }

    #[test]
    fn leading_zero_and_second_dot_are_ignored() {
        let calc = run(&digits("007"));
        assert_eq!(calc.display(), "7");
        let calc = run(&digits("1.2.3"));
        assert_eq!(calc.display(), "1.23");
    }

    #[test]
    fn display_groups_thousands() {
        assert_eq!(run(&digits("1234567.5")).display(), "1,234,567.5");
        assert_eq!(sum("999999", Op::Add, "1").display(), "1,000,000");
    }

    #[test]
    fn very_large_and_small_results_use_scientific_notation() {
        assert_eq!(format_number(1.5e16), "1.5e16");
        assert_eq!(format_number(2.5e-10), "2.5e-10");
        assert_eq!(format_number(-0.0), "0");
    }
}

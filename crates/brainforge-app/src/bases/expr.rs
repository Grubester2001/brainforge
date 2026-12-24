//! The expression language of base filters and formulas, a subset of Obsidian's:
//! literals, `file.*`, `note.*` and `formula.*` properties (a bare name is a note
//! property), `x["name with spaces"]`, method calls, `!`, `&&`, `||`, comparisons and
//! arithmetic.
//!
//! ```text
//! file.hasTag("book") && status != "done" && (rating >= 4 || note["must read"])
//! ```

use std::cmp::Ordering;
use std::fmt;

use thiserror::Error;

/// A value an expression evaluates to.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    /// Missing (an unset property, or an unknown method).
    #[default]
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number.
    Number(f64),
    /// Text, including dates (`YYYY-MM-DD`), which compare correctly as text.
    Text(String),
    /// A list.
    List(Vec<Value>),
}

impl Value {
    /// True for values a filter keeps: anything but null, `false`, 0, "" and [].
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(number) => *number != 0.0,
            Self::Text(text) => !text.is_empty(),
            Self::List(items) => !items.is_empty(),
        }
    }

    /// The number this value stands for: numbers, and text that parses as one.
    fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            Self::Text(text) => text.trim().parse().ok(),
            Self::Null | Self::Bool(_) | Self::List(_) => None,
        }
    }

    /// Order two values: numbers numerically (text that parses as a number too), text
    /// by characters, lists item by item. Null sorts before everything else.
    pub fn compare(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Null, Self::Null) => Some(Ordering::Equal),
            (Self::Null, _) => Some(Ordering::Less),
            (_, Self::Null) => Some(Ordering::Greater),
            (Self::Text(left), Self::Text(right)) => Some(left.cmp(right)),
            (Self::Bool(left), Self::Bool(right)) => Some(left.cmp(right)),
            (Self::List(left), Self::List(right)) => {
                for (left, right) in left.iter().zip(right) {
                    match left.compare(right)? {
                        Ordering::Equal => {}
                        unequal => return Some(unequal),
                    }
                }
                Some(left.len().cmp(&right.len()))
            }
            _ => self.as_number()?.partial_cmp(&other.as_number()?),
        }
    }

    /// The value as text, for methods that work on text.
    fn text(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => Ok(()),
            Self::Bool(value) => write!(formatter, "{value}"),
            // Whole numbers without a trailing `.0`, like Obsidian.
            Self::Number(number) if number.fract() == 0.0 && number.abs() < 1e15 => {
                write!(formatter, "{number:.0}")
            }
            Self::Number(number) => write!(formatter, "{number}"),
            Self::Text(text) => formatter.write_str(text),
            Self::List(items) => {
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        formatter.write_str(", ")?;
                    }
                    write!(formatter, "{item}")?;
                }
                Ok(())
            }
        }
    }
}

/// A binary operator, in no particular order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    /// `||`
    Or,
    /// `&&`
    And,
    /// `==`
    Equal,
    /// `!=`
    NotEqual,
    /// `<`
    Less,
    /// `<=`
    LessOrEqual,
    /// `>`
    Greater,
    /// `>=`
    GreaterOrEqual,
    /// `+` (numbers, or joined text)
    Add,
    /// `-`
    Subtract,
    /// `*`
    Multiply,
    /// `/`
    Divide,
}

impl BinaryOp {
    /// Binding strength: higher binds tighter.
    fn precedence(self) -> u8 {
        match self {
            Self::Or => 1,
            Self::And => 2,
            Self::Equal | Self::NotEqual => 3,
            Self::Less | Self::LessOrEqual | Self::Greater | Self::GreaterOrEqual => 4,
            Self::Add | Self::Subtract => 5,
            Self::Multiply | Self::Divide => 6,
        }
    }

    fn of(symbol: &str) -> Option<Self> {
        Some(match symbol {
            "||" => Self::Or,
            "&&" => Self::And,
            "==" => Self::Equal,
            "!=" => Self::NotEqual,
            "<" => Self::Less,
            "<=" => Self::LessOrEqual,
            ">" => Self::Greater,
            ">=" => Self::GreaterOrEqual,
            "+" => Self::Add,
            "-" => Self::Subtract,
            "*" => Self::Multiply,
            "/" => Self::Divide,
            _ => return None,
        })
    }
}

/// A parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// A literal value.
    Literal(Value),
    /// A bare name: a note property, or `file`, `note` and `formula` before a member.
    Name(String),
    /// `object.member` or `object["member"]`.
    Member(Box<Expr>, String),
    /// `object.method(arguments)`.
    Method(Box<Expr>, String, Vec<Expr>),
    /// `function(arguments)`, e.g. `today()`.
    Function(String, Vec<Expr>),
    /// `!operand`
    Not(Box<Expr>),
    /// `-operand`
    Negate(Box<Expr>),
    /// `left op right`
    Binary(Box<Expr>, BinaryOp, Box<Expr>),
}

/// An expression that cannot be parsed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message} at character {position}")]
pub struct ParseError {
    message: String,
    position: usize,
}

/// One token of an expression, with its character position.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    Name(String),
    /// An operator or punctuation, e.g. `&&`, `(`, `.`.
    Symbol(&'static str),
}

/// Two-character symbols first, so `<=` is not read as `<`.
const SYMBOLS: [&str; 19] = [
    "||", "&&", "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "!", "(", ")", "[", "]", ",",
    ".",
];

fn tokenize(source: &str) -> Result<Vec<(Token, usize)>, ParseError> {
    let mut tokens = Vec::new();
    let mut chars = source.char_indices().peekable();
    while let Some(&(position, character)) = chars.peek() {
        let rest = &source[position..];
        if character.is_whitespace() {
            chars.next();
        } else if character.is_ascii_digit() {
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(rest.len());
            let number = rest[..end].parse().map_err(|_| ParseError {
                message: format!("bad number {:?}", &rest[..end]),
                position,
            })?;
            tokens.push((Token::Number(number), position));
            for _ in 0..end {
                chars.next();
            }
        } else if character == '"' || character == '\'' {
            chars.next();
            let mut text = String::new();
            let mut closed = false;
            while let Some((_, next)) = chars.next() {
                match next {
                    '\\' => text.extend(chars.next().map(|(_, escaped)| escaped)),
                    quote if quote == character => {
                        closed = true;
                        break;
                    }
                    other => text.push(other),
                }
            }
            if !closed {
                return Err(ParseError {
                    message: "unclosed text".to_owned(),
                    position,
                });
            }
            tokens.push((Token::Text(text), position));
        } else if character.is_alphabetic() || character == '_' {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            tokens.push((Token::Name(rest[..end].to_owned()), position));
            for _ in rest[..end].chars() {
                chars.next();
            }
        } else if let Some(symbol) = SYMBOLS.iter().find(|symbol| rest.starts_with(**symbol)) {
            tokens.push((Token::Symbol(symbol), position));
            for _ in 0..symbol.len() {
                chars.next();
            }
        } else {
            return Err(ParseError {
                message: format!("unexpected {character:?}"),
                position,
            });
        }
    }
    Ok(tokens)
}

/// A recursive-descent parser over the tokens.
struct Parser {
    tokens: Vec<(Token, usize)>,
    next: usize,
    end: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.next).map(|(token, _)| token)
    }

    fn position(&self) -> usize {
        self.tokens
            .get(self.next)
            .map_or(self.end, |(_, position)| *position)
    }

    fn error(&self, message: &str) -> ParseError {
        ParseError {
            message: message.to_owned(),
            position: self.position(),
        }
    }

    /// Consume `symbol` if it comes next.
    fn eat(&mut self, symbol: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Symbol(next)) if *next == symbol);
        self.next += usize::from(found);
        found
    }

    fn expect(&mut self, symbol: &str) -> Result<(), ParseError> {
        if self.eat(symbol) {
            Ok(())
        } else {
            Err(self.error(&format!("expected {symbol:?}")))
        }
    }

    /// Binary operators by precedence climbing: operands bind to the strongest operator.
    fn binary(&mut self, min_precedence: u8) -> Result<Expr, ParseError> {
        let mut left = self.unary()?;
        loop {
            let operator = match self.peek() {
                Some(Token::Symbol(symbol)) => BinaryOp::of(symbol),
                _ => None,
            };
            let Some(operator) = operator.filter(|op| op.precedence() >= min_precedence) else {
                return Ok(left);
            };
            self.next += 1;
            let right = self.binary(operator.precedence() + 1)?;
            left = Expr::Binary(Box::new(left), operator, Box::new(right));
        }
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        if self.eat("!") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.eat("-") {
            return Ok(Expr::Negate(Box::new(self.unary()?)));
        }
        self.postfix()
    }

    fn arguments(&mut self) -> Result<Vec<Expr>, ParseError> {
        let mut arguments = Vec::new();
        if self.eat(")") {
            return Ok(arguments);
        }
        loop {
            arguments.push(self.binary(1)?);
            if self.eat(")") {
                return Ok(arguments);
            }
            self.expect(",")?;
        }
    }

    fn postfix(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.primary()?;
        loop {
            if self.eat(".") {
                let Some(Token::Name(member)) = self.peek().cloned() else {
                    return Err(self.error("expected a name after \".\""));
                };
                self.next += 1;
                expr = if self.eat("(") {
                    Expr::Method(Box::new(expr), member, self.arguments()?)
                } else {
                    Expr::Member(Box::new(expr), member)
                };
            } else if self.eat("[") {
                let Some(Token::Text(member)) = self.peek().cloned() else {
                    return Err(self.error("expected text inside \"[]\""));
                };
                self.next += 1;
                self.expect("]")?;
                expr = Expr::Member(Box::new(expr), member);
            } else {
                return Ok(expr);
            }
        }
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        let Some(token) = self.peek().cloned() else {
            return Err(self.error("unexpected end"));
        };
        self.next += 1;
        Ok(match token {
            Token::Number(number) => Expr::Literal(Value::Number(number)),
            Token::Text(text) => Expr::Literal(Value::Text(text)),
            Token::Name(name) => match name.as_str() {
                "true" => Expr::Literal(Value::Bool(true)),
                "false" => Expr::Literal(Value::Bool(false)),
                "null" => Expr::Literal(Value::Null),
                _ if self.eat("(") => Expr::Function(name, self.arguments()?),
                _ => Expr::Name(name),
            },
            Token::Symbol("(") => {
                let inner = self.binary(1)?;
                self.expect(")")?;
                inner
            }
            Token::Symbol(_) => {
                self.next -= 1;
                return Err(self.error("unexpected symbol"));
            }
        })
    }
}

/// Parse an expression.
///
/// # Arguments
///
/// * `source` - The expression, e.g. `file.hasTag("book") && rating > 3`
///
/// # Errors
///
/// Returns a [`ParseError`] naming the problem and where it is.
///
/// # Examples
///
/// ```
/// use brainforge_app::bases::expr::{parse, Expr};
///
/// assert!(matches!(parse("rating >= 4").unwrap(), Expr::Binary(..)));
/// assert!(parse("rating >=").is_err());
/// ```
pub fn parse(source: &str) -> Result<Expr, ParseError> {
    let mut parser = Parser {
        tokens: tokenize(source)?,
        next: 0,
        end: source.len(),
    };
    let expr = parser.binary(1)?;
    if parser.next < parser.tokens.len() {
        return Err(parser.error("unexpected text"));
    }
    Ok(expr)
}

/// Where an expression's names get their values: the row being evaluated.
pub trait Scope {
    /// `file.<name>`, e.g. `file.name`.
    fn file(&self, name: &str) -> Value;
    /// `file.<method>(arguments)`, e.g. `file.hasTag("book")`.
    fn file_method(&self, method: &str, arguments: &[Value]) -> Value;
    /// `note.<name>`, or a bare `<name>`: a frontmatter property.
    fn note(&self, name: &str) -> Value;
    /// `formula.<name>`: a formula of the base.
    fn formula(&self, name: &str) -> Value;
    /// Today's date, `YYYY-MM-DD`, for `today()`.
    fn today(&self) -> Value;
}

/// Evaluate an expression in `scope`. Anything that does not apply (an unknown name,
/// a method on the wrong type) is null rather than an error, like Obsidian.
///
/// # Arguments
///
/// * `expr` - The parsed expression
/// * `scope` - Values of names in the row being evaluated
///
/// # Returns
///
/// The expression's value
pub fn evaluate(expr: &Expr, scope: &dyn Scope) -> Value {
    match expr {
        Expr::Literal(value) => value.clone(),
        Expr::Name(name) => scope.note(name),
        Expr::Member(object, member) => match object.as_ref() {
            Expr::Name(name) if name == "file" => scope.file(member),
            Expr::Name(name) if name == "note" => scope.note(member),
            Expr::Name(name) if name == "formula" => scope.formula(member),
            other => member_of(&evaluate(other, scope), member),
        },
        Expr::Method(object, method, arguments) => {
            let arguments: Vec<Value> = arguments
                .iter()
                .map(|argument| evaluate(argument, scope))
                .collect();
            match object.as_ref() {
                Expr::Name(name) if name == "file" => scope.file_method(method, &arguments),
                other => method_of(&evaluate(other, scope), method, &arguments),
            }
        }
        Expr::Function(name, _) => match name.as_str() {
            "today" => scope.today(),
            _ => Value::Null,
        },
        Expr::Not(operand) => Value::Bool(!evaluate(operand, scope).is_truthy()),
        Expr::Negate(operand) => evaluate(operand, scope)
            .as_number()
            .map_or(Value::Null, |number| Value::Number(-number)),
        Expr::Binary(left, operator, right) => binary(left, *operator, right, scope),
    }
}

fn binary(left: &Expr, operator: BinaryOp, right: &Expr, scope: &dyn Scope) -> Value {
    let left = evaluate(left, scope);
    // `&&` and `||` stop early, so the right side is only evaluated when needed.
    match operator {
        BinaryOp::And if !left.is_truthy() => return Value::Bool(false),
        BinaryOp::Or if left.is_truthy() => return Value::Bool(true),
        BinaryOp::And | BinaryOp::Or => return Value::Bool(evaluate(right, scope).is_truthy()),
        _ => {}
    }
    let right = evaluate(right, scope);
    let ordering = || left.compare(&right);
    let arithmetic = |apply: fn(f64, f64) -> f64| match (left.as_number(), right.as_number()) {
        (Some(left), Some(right)) => Value::Number(apply(left, right)),
        _ => Value::Null,
    };
    match operator {
        BinaryOp::Equal => Value::Bool(ordering() == Some(Ordering::Equal)),
        BinaryOp::NotEqual => Value::Bool(ordering() != Some(Ordering::Equal)),
        BinaryOp::Less => Value::Bool(ordering() == Some(Ordering::Less)),
        BinaryOp::LessOrEqual => Value::Bool(ordering().is_some_and(Ordering::is_le)),
        BinaryOp::Greater => Value::Bool(ordering() == Some(Ordering::Greater)),
        BinaryOp::GreaterOrEqual => Value::Bool(ordering().is_some_and(Ordering::is_ge)),
        BinaryOp::Add => match (&left, &right) {
            (Value::Null, _) | (_, Value::Null) => Value::Null,
            (Value::Number(left), Value::Number(right)) => Value::Number(left + right),
            _ => Value::Text(format!("{left}{right}")),
        },
        BinaryOp::Subtract => arithmetic(|left, right| left - right),
        BinaryOp::Multiply => arithmetic(|left, right| left * right),
        BinaryOp::Divide => arithmetic(|left, right| left / right),
        BinaryOp::And | BinaryOp::Or => unreachable!("handled above"),
    }
}

/// `value.member` for plain values.
fn member_of(value: &Value, member: &str) -> Value {
    match (value, member) {
        (Value::Text(text), "length") => Value::Number(text.chars().count() as f64),
        (Value::List(items), "length") => Value::Number(items.len() as f64),
        _ => Value::Null,
    }
}

/// `value.method(arguments)` for plain values.
fn method_of(value: &Value, method: &str, arguments: &[Value]) -> Value {
    let first = arguments.first();
    match (value, method) {
        (Value::List(items), "contains") => Value::Bool(first.is_some_and(|wanted| {
            items
                .iter()
                .any(|item| item.compare(wanted) == Some(Ordering::Equal))
        })),
        (Value::Null, "isEmpty") => Value::Bool(true),
        (Value::List(items), "isEmpty") => Value::Bool(items.is_empty()),
        (Value::Null, _) => Value::Null,
        (_, "contains") => {
            Value::Bool(first.is_some_and(|wanted| value.text().contains(&wanted.text())))
        }
        (_, "startsWith") => {
            Value::Bool(first.is_some_and(|wanted| value.text().starts_with(&wanted.text())))
        }
        (_, "endsWith") => {
            Value::Bool(first.is_some_and(|wanted| value.text().ends_with(&wanted.text())))
        }
        (_, "lower") => Value::Text(value.text().to_lowercase()),
        (_, "upper") => Value::Text(value.text().to_uppercase()),
        (_, "isEmpty") => Value::Bool(!value.is_truthy() && !matches!(value, Value::Bool(_))),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A note with `rating: 4`, `status: done`, `tags: [a, b]` and formula `double`.
    struct Row;

    impl Scope for Row {
        fn file(&self, name: &str) -> Value {
            match name {
                "name" => Value::Text("Dune.md".to_owned()),
                _ => Value::Null,
            }
        }

        fn file_method(&self, method: &str, arguments: &[Value]) -> Value {
            Value::Bool(method == "hasTag" && arguments == [Value::Text("book".to_owned())])
        }

        fn note(&self, name: &str) -> Value {
            match name {
                "rating" => Value::Number(4.0),
                "status" => Value::Text("done".to_owned()),
                "my tags" => Value::List(vec![
                    Value::Text("a".to_owned()),
                    Value::Text("b".to_owned()),
                ]),
                _ => Value::Null,
            }
        }

        fn formula(&self, name: &str) -> Value {
            match name {
                "double" => Value::Number(8.0),
                _ => Value::Null,
            }
        }

        fn today(&self) -> Value {
            Value::Text("2026-12-24".to_owned())
        }
    }

    fn eval(source: &str) -> Value {
        evaluate(&parse(source).expect(source), &Row)
    }

    #[test]
    fn operators_follow_precedence_and_types() {
        assert_eq!(eval("1 + 2 * 3"), Value::Number(7.0));
        assert_eq!(eval("(1 + 2) * 3 == 9 && !false"), Value::Bool(true));
        assert_eq!(eval("rating >= 4 && status != \"todo\""), Value::Bool(true));
        assert_eq!(eval("rating > \"10\""), Value::Bool(false));
        assert_eq!(eval("\"2026-01-01\" < today()"), Value::Bool(true));
        assert_eq!(eval("missing || 'x' + 1"), Value::Bool(true));
        assert_eq!(eval("missing + 1"), Value::Null);
        assert_eq!(eval("-rating + formula.double"), Value::Number(4.0));
    }

    #[test]
    fn members_and_methods() {
        assert_eq!(eval("file.hasTag(\"book\")"), Value::Bool(true));
        assert_eq!(eval("file.name.endsWith('.md')"), Value::Bool(true));
        assert_eq!(eval("note[\"my tags\"].contains(\"b\")"), Value::Bool(true));
        assert_eq!(eval("note[\"my tags\"].length"), Value::Number(2.0));
        assert_eq!(eval("status.upper()"), Value::Text("DONE".to_owned()));
        assert_eq!(eval("missing.isEmpty()"), Value::Bool(true));
        assert_eq!(eval("missing.lower()"), Value::Null);
    }

    #[test]
    fn parse_errors_say_where() {
        assert_eq!(
            parse("rating >= ").map_err(|error| error.to_string()),
            Err("unexpected end at character 10".to_owned())
        );
        assert!(parse("a b").is_err());
        assert!(parse("'open").is_err());
        assert!(parse("x[1]").is_err());
        assert!(parse("f(a,").is_err());
    }

    #[test]
    fn values_display_like_obsidian() {
        assert_eq!(Value::Number(3.0).to_string(), "3");
        assert_eq!(Value::Number(2.5).to_string(), "2.5");
        assert_eq!(eval("note[\"my tags\"]").to_string(), "a, b");
        assert_eq!(Value::Null.to_string(), "");
    }
}

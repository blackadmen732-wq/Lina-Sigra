use std::io::Read;

fn is_number(tok: &str) -> bool {
    let digits = tok.strip_prefix('-').unwrap_or(tok);
    !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit())
}

fn evaluate(line: &str) -> Option<i64> {
    let mut stack: Vec<i64> = Vec::new();
    for tok in line.split_whitespace() {
        if is_number(tok) {
            stack.push(tok.parse().ok()?);
        } else if ["+", "-", "*", "/"].contains(&tok) {
            let b = stack.pop()?;
            let a = stack.pop()?;
            stack.push(match tok {
                "+" => a + b,
                "-" => a - b,
                "*" => a * b,
                _ => {
                    if b == 0 {
                        return None;
                    }
                    a / b
                }
            });
        } else {
            return None;
        }
    }
    if stack.len() == 1 { Some(stack[0]) } else { None }
}

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    for line in input.lines() {
        match evaluate(line) {
            Some(v) => println!("{}", v),
            None => println!("error"),
        }
    }
}

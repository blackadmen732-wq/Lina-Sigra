use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut lines = input.lines();
    let mut current = match lines.next() {
        Some(l) => l,
        None => return,
    };
    for line in lines {
        if line != current {
            println!("{}", current);
            current = line;
        }
    }
}

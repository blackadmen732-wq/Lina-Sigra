use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut previous: Option<&str> = None;
    for line in input.lines() {
        if previous != Some(line) {
            println!("{}", line);
        }
        previous = Some(line);
    }
}

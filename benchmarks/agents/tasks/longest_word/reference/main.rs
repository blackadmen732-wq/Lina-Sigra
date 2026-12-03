use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut best = "";
    for word in input.split(|c| c == ' ' || c == '\t' || c == '\n') {
        if word.len() > best.len() {
            best = word;
        }
    }
    println!("{}", best);
}

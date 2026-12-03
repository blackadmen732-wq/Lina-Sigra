use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    for line in input.lines() {
        println!("{}", line.chars().filter(|c| "aeiouAEIOU".contains(*c)).count());
    }
}

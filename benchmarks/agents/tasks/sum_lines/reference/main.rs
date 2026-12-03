use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut total: i64 = 0;
    for line in input.lines() {
        let t = line.trim();
        if !t.is_empty() {
            total += t.parse::<i64>().unwrap();
        }
    }
    println!("{}", total);
}

use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut lines = input.lines();
    let shift: i64 = lines.next().unwrap().trim().parse().unwrap();
    let shift = shift.rem_euclid(26) as u8;
    for line in lines {
        let out: String = line
            .bytes()
            .map(|c| match c {
                b'a'..=b'z' => ((c - b'a' + shift) % 26 + b'a') as char,
                b'A'..=b'Z' => ((c - b'A' + shift) % 26 + b'A') as char,
                _ => c as char,
            })
            .collect();
        println!("{}", out);
    }
}

use std::io::Read;

fn main() {
    const LIMIT: usize = 100000;
    let mut sieve = vec![true; LIMIT + 1];
    sieve[0] = false;
    sieve[1] = false;
    let mut i = 2;
    while i * i <= LIMIT {
        if sieve[i] {
            let mut j = i * i;
            while j <= LIMIT {
                sieve[j] = false;
                j += i;
            }
        }
        i += 1;
    }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    for line in input.lines() {
        let v: Vec<usize> = line.split_whitespace().map(|x| x.parse().unwrap()).collect();
        println!("{}", (v[0]..=v[1]).filter(|&n| sieve[n]).count());
    }
}

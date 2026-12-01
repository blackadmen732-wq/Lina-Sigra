fn main() {
    let mut x: i64 = 42;
    let mut xs: Vec<i64> = Vec::with_capacity(1000000);
    for _ in 0..1000000 {
        x = (x * 1103515245 + 12345) % 2147483648;
        xs.push(x);
    }
    xs.sort();
    println!("{} {} {}", xs[0], xs[500000], xs[999999]);
}

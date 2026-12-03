use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut values: Vec<i64> = input.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).map(|l| l.parse().unwrap()).collect();
    values.sort();
    let n = values.len();
    if n == 0 {
        println!("none");
    } else if n % 2 == 1 {
        println!("{}", values[n / 2]);
    } else {
        let total = values[n / 2 - 1] + values[n / 2];
        if total % 2 == 0 {
            println!("{}", total / 2);
        } else {
            let sign = if total < 0 { "-" } else { "" };
            println!("{}{}.5", sign, total.abs() / 2);
        }
    }
}

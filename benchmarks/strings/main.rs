use std::fmt::Write;

fn main() {
    let mut s = String::new();
    for i in 0..300000 {
        write!(s, "{},", i).unwrap();
    }
    let parts: Vec<&str> = s.split(',').collect();
    let mut total: i64 = 0;
    for p in &parts {
        if let Ok(v) = p.parse::<i64>() {
            total += v;
        }
    }
    println!("{} {} {}", s.len(), parts.len(), total);
}

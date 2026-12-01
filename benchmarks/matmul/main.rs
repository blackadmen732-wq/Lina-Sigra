fn main() {
    let n = 200usize;
    let mut a: Vec<Vec<f64>> = Vec::new();
    let mut b: Vec<Vec<f64>> = Vec::new();
    for i in 0..n {
        let mut ra = Vec::new();
        let mut rb = Vec::new();
        for j in 0..n {
            ra.push(((i * j) % 7) as f64 / 7.0);
            rb.push(((i + j) % 5) as f64 / 5.0);
        }
        a.push(ra);
        b.push(rb);
    }
    let mut total = 0.0;
    for i in 0..n {
        for j in 0..n {
            let mut s = 0.0;
            for k in 0..n {
                s += a[i][k] * b[k][j];
            }
            total += s;
        }
    }
    println!("{:.6}", total);
}

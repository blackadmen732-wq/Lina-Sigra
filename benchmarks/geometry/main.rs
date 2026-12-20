// Same point-cloud workload as main.sg, with checked integer arithmetic.
struct Vertex { x: f64, y: f64, z: f64 }
fn main() {
    let count: i64 = 2_000_000;
    let mut vertices = Vec::with_capacity(count as usize);
    for i in 0..count {
        let x = (i % 1000) as f64;
        let z = (i / 1000) as f64;
        let y = ((i % 31) * (i % 17)) as f64 * 0.125;
        vertices.push(Vertex { x, y, z });
    }
    let mut checksum = 0.0;
    for v in &vertices {
        let x = v.x * 0.75 + v.z * 0.25;
        let z = v.z * 0.75 - v.x * 0.25;
        let y = v.y * 1.5 + 2.0;
        checksum += x + y + z;
    }
    println!("{checksum:.3}");
}

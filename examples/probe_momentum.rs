fn main() {
    let a: Vec<f64> = std::env::args().skip(1).map(|x| x.parse().unwrap()).collect();
    for n in &a[1..] { rheon::voxel_material::MovingCutTank::probe(*n as u32, a[0]); }
}

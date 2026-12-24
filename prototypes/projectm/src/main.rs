mod egl; mod pm; mod render; mod sweep; mod window;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a[0].as_str() { "sweep" => sweep::run(&a[1..]), "window" => window::run(&a[1..]), _ => panic!() }
}

//! Look up one point in the tables:
//! `cargo run -p rise-thermo --example point -- LOX LH2 1.0 2e6 6`
//! (oxidizer, fuel, mixture ratio, chamber pressure in Pa, expansion ratio)
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() != 5 {
        eprintln!("usage: point OXIDIZER FUEL MR PC_PA EPS");
        std::process::exit(2);
    }
    let p = rise_thermo::TableThermo::default().lookup(
        &a[0],
        &a[1],
        a[2].parse().ok(),
        a[3].parse().unwrap(),
        a[4].parse().unwrap(),
    );
    println!("{p:?}");
}

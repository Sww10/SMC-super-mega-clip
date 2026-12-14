//! cargo run -p smc-win --example shot -- <folder>: a picture of every monitor, and how long it took.

fn main() {
    smc_win::dpi::enable();
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("a folder"));
    for (i, m) in smc_win::monitor::all().iter().enumerate() {
        let start = std::time::Instant::now();
        let p = smc_win::capture::take(m).expect("a picture");
        let taken = start.elapsed();
        p.save(&dir.join(format!("screen{i}.png"))).expect("saved");
        println!("{}x{} taken in {taken:?}, saved after {:?}", p.width, p.height, start.elapsed());
    }
}

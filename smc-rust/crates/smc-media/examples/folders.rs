//! Show what "Find clips" offers on these drives: `cargo run --release -p smc-media --example folders -- C:\ D:\`
//! With `--in` before them: whether each folder belongs to a game.

use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--in") {
        args[1..].iter().for_each(|d| println!("{:5} {d}", smc_media::programs::belongs_to_program(Path::new(d))));
        return;
    }
    let start = std::time::Instant::now();
    let drives: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
    for f in smc_media::folders::find(&[], &drives, &[]) {
        println!("{:4} {:6} MB  {}", f.clips, f.bytes >> 20, f.path.display());
    }
    println!("{:.1} s", start.elapsed().as_secs_f32());
}

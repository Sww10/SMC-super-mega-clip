//! cargo run -p smc-win --example notice        a message over everything, for 6 seconds
//! Unlike in SMC, screenshots can see it here.

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    let n = smc_win::notice::Notices::start(true, || println!("clicked"))?;
    let m = smc_win::notice::Message {
        title: "Clip saved".into(),
        text: "هدف Grand Theft Auto V · last 1 min".into(),
        hint: "CTRL + F9 opens it".into(),
        icon: '\u{E73E}',
        button: Some("Open".into()),
        ink: (0, 0, 0),
        accent: (0x1a, 0xe5, 0xff),
        background: (0x18, 0x1a, 0x32),
        foreground: (0xf4, 0xf5, 0xfb),
        muted: (0x9a, 0x9e, 0xc4),
        millis: 6000,
        keys: vec![],
    };
    // Without a button first.
    n.show(smc_win::notice::Message {
        title: "Recording".into(),
        text: "ALT + R stops it".into(),
        hint: String::new(),
        button: None,
        icon: '\u{E7C8}',
        accent: (0xff, 0x4d, 0x6a),
        ..m.clone()
    });
    std::thread::sleep(std::time::Duration::from_millis(2000));
    let keys = [("ALT + S", "Save the last 1 min"), ("ALT + R", "Start / stop recording"), ("ALT + X", "Screenshot"), ("CTRL + SHIFT + F9", "Open SMC")];
    n.show(smc_win::notice::Message {
        title: "ROB RUN".into(),
        text: "SMC is ready  ·  instant replay is on".into(),
        hint: String::new(),
        button: None,
        keys: keys.map(|(a, b)| (a.into(), b.into())).into(),
        ..m.clone()
    });
    std::thread::sleep(std::time::Duration::from_millis(4000));
    n.show(m);
    // A picture may follow: cargo run -p smc-win --example notice -- <picture>
    if let Some(p) = std::env::args().nth(1) {
        n.picture(p.into());
    }
    std::thread::sleep(std::time::Duration::from_millis(6500));
    Ok(())
}

#[cfg(not(windows))]
fn main() {}

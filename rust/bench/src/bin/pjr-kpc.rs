//! `pjr-kpc enable|disable|check`: switches Apple's hardware counters on for every thread so the
//! unprivileged bench can read branch mispredicts (`rust/bench/src/kpc.rs`). `enable` and `disable` need root and run only from a root-owned installed copy named
//! in one sudo rule allowing only those two verbs, installed by the device owner; `check` needs no root and reads this thread's
//! counters, proving an unprivileged reader sees them.

#[cfg(target_os = "macos")]
#[path = "../kpc.rs"]
mod kpc;

#[cfg(target_os = "macos")]
fn main() {
    let verb = std::env::args().nth(1).unwrap_or_default();
    let result = match verb.as_str() {
        "enable" => kpc::enable(),
        "disable" => kpc::disable(),
        "check" => match kpc::Reader::new().and_then(|reader| reader.read()) {
            Some(counts) => {
                println!(
                    "cycles {} instructions {} branches {} mispredicts {}",
                    counts[kpc::CYCLES],
                    counts[kpc::INSTRUCTIONS],
                    counts[kpc::BRANCHES],
                    counts[kpc::MISPREDICTS]
                );
                Ok(())
            }
            None => Err("counters not readable: run `sudo pjr-kpc enable` first".into()),
        },
        _ => Err("usage: pjr-kpc enable|disable|check".into()),
    };
    if let Err(message) = result {
        eprintln!("pjr-kpc: {message}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("pjr-kpc: Apple Silicon counters only; on Linux use `perf stat`");
    std::process::exit(1);
}

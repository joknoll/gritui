use std::{
    env,
    error::Error,
    hint::black_box,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub fn run(backend: &str, mut status: impl FnMut(&Path) -> Result<Vec<String>>) -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mode = args.next();
    let root = args.next().map(PathBuf::from);
    let repetitions = args.next();
    let (Some(mode), Some(root)) = (mode, root) else {
        return Err(io::Error::other("usage: probe status <repo> | bench <repo> <runs>").into());
    };
    match mode.to_str() {
        Some("status") => {
            let mut rows = status(&root)?;
            rows.sort_unstable();
            for row in rows {
                println!("{row}");
            }
        }
        Some("bench") => {
            let n: usize = repetitions
                .as_deref()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse().ok())
                .filter(|n| *n >= 10)
                .ok_or_else(|| io::Error::other("bench needs at least 10 runs"))?;
            for _ in 0..3 {
                black_box(status(&root)?);
            }
            let mut times = Vec::with_capacity(n);
            for _ in 0..n {
                let start = Instant::now();
                let rows = status(&root)?;
                times.push(start.elapsed());
                black_box(rows);
            }
            times.sort_unstable();
            println!(
                "{backend}\t{n}\t{:.3}\t{:.3}",
                millis(times[(n - 1) / 2]),
                millis(times[(n - 1) - (n / 20)]),
            );
        }
        _ => return Err(io::Error::other("mode must be status or bench").into()),
    }
    Ok(())
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1_000.0
}

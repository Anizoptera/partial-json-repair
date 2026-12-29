use super::Subject;
use std::hint::black_box;
use std::time::{Duration, Instant};

pub(super) fn measure(subject: &Subject, input: &[u8]) -> f64 {
    elapsed(|| (subject.run)(black_box(input)))
}

/// Timing for one subject on one input.
///
/// Minimum WITHIN the process, never a mean: everything else on the machine can only ADD time, so
/// the minimum converges on what the code costs uncontended while an average tracks how busy the
/// machine was. The error bar comes from separate PROCESSES, which is the caller's job — batches
/// inside one process share a JIT-free but still shared heap layout, allocator state and CPU
/// frequency, so their agreement measures the process rather than reproducibility.
///
/// Stops on convergence rather than a fixed batch count: a fixed count gives a fast subject no
/// chance to find an uncontended run and biases its first moment upward. The wall-clock budget is
/// what bounds the patience.
///
/// The sequence and constants transliterate `estimate` in `bench/estimator.ts`, so a Rust cell and a
/// JavaScript cell in `baseline.json` come from the same estimator; `bench/MEASUREMENT.md` owns the
/// reasons, and the two change together.
pub(super) fn elapsed<T, F: FnMut() -> T>(mut run: F) -> f64 {
    const MIN_BATCH_MS: f64 = 0.5;
    const PATIENCE: u32 = 25;
    const MAX_BATCHES: u32 = 200;
    const BUDGET: Duration = Duration::from_millis(200);
    const WARMUP: usize = 100;
    let batch = |run: &mut F, k: usize| -> f64 {
        let start = Instant::now();
        for _ in 0..k {
            black_box(run());
        }
        start.elapsed().as_secs_f64() * 1e3
    };

    // Calibrate a batch long enough that the clock's own resolution is not part of the reading. A
    // zero reading is under one clock step, so it doubles rather than aiming from an invented value.
    let mut k = 1usize;
    loop {
        let ms = batch(&mut run, k);
        if ms >= MIN_BATCH_MS {
            break;
        }
        let aim = (k as f64 * MIN_BATCH_MS / ms.max(0.01)).ceil() as usize;
        k = if ms == 0.0 { k * 2 } else { (k * 2).max(aim) };
    }

    // Floor the warm-up in INVOCATIONS, not milliseconds: a slow subject satisfies a duration-based
    // calibration on its first call and would be timed cold for ever. Half the budget at most, so a
    // subject slow enough to spend it warming still leaves something to measure.
    let started = Instant::now();
    let mut warmed = 0;
    while warmed < k.max(WARMUP) && started.elapsed() < BUDGET / 2 {
        black_box(run());
        warmed += 1;
    }

    let mut best = f64::INFINITY;
    let mut unbeaten = 0;
    for _ in 0..MAX_BATCHES {
        let ms = batch(&mut run, k);
        if ms < best {
            best = ms;
            unbeaten = 0;
        } else {
            unbeaten += 1;
            if unbeaten >= PATIENCE {
                break;
            }
        }
        if started.elapsed() > BUDGET {
            break;
        }
    }
    best * 1e6 / k as f64
}

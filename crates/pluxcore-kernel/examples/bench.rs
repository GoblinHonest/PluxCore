//! Kernel performance budgets, Winc-style: measure, print, and fail
//! loudly when a budget is exceeded. Run with:
//! `cargo run --release --example bench`
//!
//! Budgets are generous ceilings for CI-class hardware, not targets;
//! tighten them as the kernel matures. A regression that crosses a
//! budget should be a deliberate decision, never a surprise.

#![forbid(unsafe_code)]

use std::time::Instant;

use pluxcore_abstractions::{MANIFEST_SCHEMA, Manifest};
use pluxcore_kernel::{Kernel, Limits};

const WAT: &str = r#"
(module
  (func (export "double") (param i64) (result i64)
    (i64.mul (local.get 0) (i64.const 2))))
"#;

/// Compute-heavy plugin: 10k-iteration loop per call. This is where
/// fuel metering (per-instruction checks) vs epoch interruption
/// (deadline checks) actually diverge.
const LOOP_WAT: &str = r#"
(module
  (func (export "sum") (param i64) (result i64)
    (local $i i64) (local $acc i64)
    (block $done
      (loop $l
        (br_if $done (i64.ge_s (local.get $i) (i64.const 10000)))
        (local.set $acc (i64.add (local.get $acc) (local.get $i)))
        (local.set $i (i64.add (local.get $i) (i64.const 1)))
        (br $l)))
    (i64.add (local.get $acc) (local.get 0))))
"#;

fn manifest(id: &str) -> Manifest {
    Manifest {
        schema: MANIFEST_SCHEMA,
        id: id.into(),
        name: id.into(),
        version: "1.0.0".into(),
        requires: vec![],
        provides: vec![],
        capabilities: vec![],
        kind: pluxcore_abstractions::PluginKind::default(),
    }
}

fn report(name: &str, micros: f64, budget_micros: f64) -> bool {
    let ok = micros <= budget_micros;
    println!(
        "[bench] {name:<28} {micros:>10.1} us  budget {budget_micros:>10.1} us  {}",
        if ok { "OK" } else { "OVER BUDGET" }
    );
    ok
}

/// Compute-heavy calls under fuel vs epoch, same plugin, same calls.
fn bench_compute_modes() -> bool {
    let calls = 2_000i64;
    let mut fuel = Kernel::new().expect("fuel kernel");
    fuel.install(manifest("bench.loop"), LOOP_WAT.as_bytes())
        .expect("install");
    fuel.enable("bench.loop").expect("enable");
    let start = Instant::now();
    let mut acc = 0i64;
    for i in 0..calls {
        acc += fuel.call_i64("bench.loop", "sum", i).expect("call");
    }
    #[allow(clippy::cast_precision_loss)]
    let fuel_us = start.elapsed().as_secs_f64() * 1e6 / calls as f64;
    std::hint::black_box(acc);

    let mut epoch = Kernel::with_epoch_deadline(
        std::collections::HashSet::new(),
        Limits::default(),
        std::time::Duration::from_secs(10),
    )
    .expect("epoch kernel");
    epoch
        .install(manifest("bench.loop"), LOOP_WAT.as_bytes())
        .expect("install");
    epoch.enable("bench.loop").expect("enable");
    let start = Instant::now();
    let mut acc = 0i64;
    for i in 0..calls {
        acc += epoch.call_i64("bench.loop", "sum", i).expect("call");
    }
    #[allow(clippy::cast_precision_loss)]
    let epoch_us = start.elapsed().as_secs_f64() * 1e6 / calls as f64;
    std::hint::black_box(acc);

    let ok = report("compute_fuel_avg", fuel_us, 500.0);
    ok & report("compute_epoch_avg", epoch_us, 500.0)
}

fn main() {
    let mut all_ok = true;

    // Kernel creation (engine + JIT setup).
    let start = Instant::now();
    let mut kernel = Kernel::new().expect("kernel");
    all_ok &= report(
        "kernel_create",
        start.elapsed().as_secs_f64() * 1e6,
        50_000.0,
    );

    // Install: manifest validation + Wasm compile.
    let start = Instant::now();
    kernel
        .install(manifest("bench.plugin"), WAT.as_bytes())
        .expect("install");
    all_ok &= report(
        "install_compile",
        start.elapsed().as_secs_f64() * 1e6,
        20_000.0,
    );

    // Enable: instantiate + link.
    let start = Instant::now();
    kernel.enable("bench.plugin").expect("enable");
    all_ok &= report(
        "enable_instantiate",
        start.elapsed().as_secs_f64() * 1e6,
        5_000.0,
    );

    // Call overhead: 100k calls, average.
    let calls = 100_000i64;
    let start = Instant::now();
    let mut acc = 0i64;
    for i in 0..calls {
        acc += kernel.call_i64("bench.plugin", "double", i).expect("call");
    }
    #[allow(clippy::cast_precision_loss)]
    let per_call = start.elapsed().as_secs_f64() * 1e6 / calls as f64;
    std::hint::black_box(acc);
    all_ok &= report("call_i64_avg", per_call, 5.0);

    // Batch call overhead: 100k invocations in one kernel entry.
    let args: Vec<i64> = (0..calls).collect();
    let start = Instant::now();
    let out = kernel
        .call_i64_batch("bench.plugin", "double", &args)
        .expect("batch");
    #[allow(clippy::cast_precision_loss)]
    let per_call = start.elapsed().as_secs_f64() * 1e6 / calls as f64;
    std::hint::black_box(out);
    all_ok &= report("call_i64_batch_avg", per_call, 5.0);

    all_ok &= bench_compute_modes();

    // Hot install of 50 plugins (compile each).
    let start = Instant::now();
    for i in 0..50 {
        let id = format!("bench.p{i}");
        kernel
            .install(manifest(&id), WAT.as_bytes())
            .expect("install");
        kernel.enable(&id).expect("enable");
    }
    all_ok &= report(
        "hot_install_50_plugins",
        start.elapsed().as_secs_f64() * 1e6,
        500_000.0,
    );

    // AOT disk cache: a fresh kernel installs from the compiled
    // artifact instead of recompiling (cold-start path).
    let cache_dir =
        std::env::temp_dir().join(format!("pluxcore-bench-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache_dir);
    {
        let mut warm = Kernel::with_aot_cache(&cache_dir).expect("warm kernel");
        warm.install(manifest("bench.cached"), WAT.as_bytes())
            .expect("warm install");
    }
    let mut cold = Kernel::with_aot_cache(&cache_dir).expect("cold kernel");
    let start = Instant::now();
    cold.install(manifest("bench.cached"), WAT.as_bytes())
        .expect("cached install");
    all_ok &= report(
        "install_aot_cached",
        start.elapsed().as_secs_f64() * 1e6,
        5_000.0,
    );
    let _ = std::fs::remove_dir_all(&cache_dir);

    if all_ok {
        println!("[bench] all budgets OK");
    } else {
        eprintln!("[bench] BUDGET EXCEEDED");
        std::process::exit(1);
    }
}

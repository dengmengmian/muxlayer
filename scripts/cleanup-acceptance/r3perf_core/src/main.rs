use muxlayer_cleanup::disk::{scan_disk, DiskProgress};
use muxlayer_cleanup::dupes::{scan_duplicates, DupProgress, DupScanOptions};
use muxlayer_cleanup::large::{scan_large_files, LargeProgress, LargeScanOptions};
use muxlayer_cleanup::protection::ProtectionPolicy;
use std::path::PathBuf;
use std::time::Instant;

fn stats(mut vals: Vec<f64>) -> serde_json::Value {
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = vals.len();
    let min = vals[0];
    let max = vals[n - 1];
    let median = if n % 2 == 1 { vals[n / 2] } else { (vals[n / 2 - 1] + vals[n / 2]) / 2.0 };
    let mean = vals.iter().sum::<f64>() / n as f64;
    serde_json::json!({"n": n, "min_ms": min, "median_ms": median, "mean_ms": mean, "max_ms": max})
}

fn bench<F: FnMut()>(mut f: F, n: usize) -> serde_json::Value {
    let mut vals = Vec::new();
    for _ in 0..n {
        let t = Instant::now();
        f();
        vals.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    stats(vals)
}

fn main() {
    let lab = PathBuf::from(std::env::var("R3_LAB").expect("R3_LAB"));
    let out = std::env::args().nth(1).unwrap_or_else(|| "/tmp/r3-core-perf.json".to_string());
    let tree = lab.join("lab/scan/tree");
    let cancel_tree = lab.join("lab/scan/cancel-tree");
    let large = lab.join("lab/scan/large");
    let dupes = lab.join("lab/scan/dupes");
    let docs = lab.join("lab/home/Documents");
    let policy = ProtectionPolicy::new(&[], &[]);
    let mut results = serde_json::Map::new();
    let mode = if cfg!(debug_assertions) { "debug" } else { "release" };
    results.insert("mode".into(), serde_json::Value::String(mode.into()));
    results.insert(
        "disk_tree".into(),
        bench(
            || {
                let _ = scan_disk(&tree, &|| false, &|_p: DiskProgress| {});
            },
            5,
        ),
    );
    results.insert(
        "disk_30k_files_cancel_tree".into(),
        bench(
            || {
                let snap = scan_disk(&cancel_tree, &|| false, &|_p: DiskProgress| {});
                assert_eq!(snap.state, "completed");
            },
            2,
        ),
    );
    results.insert(
        "large_scan".into(),
        bench(
            || {
                let opts = LargeScanOptions {
                    roots: vec![large.to_string_lossy().into_owned()],
                    min_size_bytes: 1024 * 1024,
                    ..Default::default()
                };
                let res = scan_large_files(&opts, None, &policy, &|| false, &|_p: LargeProgress| {});
                assert!(res.files.len() >= 7);
            },
            5,
        ),
    );
    results.insert(
        "duplicate_scan".into(),
        bench(
            || {
                let opts = DupScanOptions {
                    roots: vec![dupes.to_string_lossy().into_owned(), docs.to_string_lossy().into_owned()],
                    min_size_bytes: 0,
                    ..Default::default()
                };
                let res = scan_duplicates(&opts, None, &policy, &|| false, &|_p: DupProgress| {});
                let _ = res.groups.len();
            },
            5,
        ),
    );
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(results)).unwrap();
    std::fs::write(&out, &json).unwrap();
    println!("{json}");
}

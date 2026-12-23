//! Throughput of the engine: `cargo run --release --example bench [MB] [threads...]`
use enigmatrix_core::*;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse::<usize>().expect("a number"));
    let mb = args.next().unwrap_or(256);
    let threads: Vec<usize> = args.collect();
    let dir = std::env::temp_dir();
    let [plain, enc, dec] = ["plain", "enc", "dec"].map(|n| dir.join(format!("enigmatrix-bench-{n}")));
    let mut data: Vec<u8> = (0..mb * BLOCK_SIZE).map(|i| ((i * i) >> 9) as u8).collect();
    std::fs::write(&plain, &data).unwrap();
    let speed = |t: Instant| mb as f64 / t.elapsed().as_secs_f64();
    let cipher = Cipher::new(b"testing@123");
    for threads in if threads.is_empty() { vec![1, 0] } else { threads } {
        let t = Instant::now();
        cipher.process_parallel(Direction::Encrypt, 0, &mut data, threads);
        let memory = speed(t);
        let options = Options { threads, progress: None };
        let t = Instant::now();
        encrypt_file(&plain, &enc, b"testing@123", None, options).unwrap();
        let encrypt = speed(t);
        let t = Instant::now();
        decrypt_file(&enc, &dec, Secret::Key(b"testing@123"), options).unwrap();
        println!("{threads} threads: memory {memory:.0}, encrypt file {encrypt:.0}, decrypt file {:.0} MB/s", speed(t));
    }
    for f in [plain, enc, dec] {
        let _ = std::fs::remove_file(f);
    }
}

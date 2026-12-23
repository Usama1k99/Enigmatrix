//! Where does the time go when several threads share a file? No cipher involved.
use std::fs::*;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::time::Instant;
const MB: usize = 1 << 20;
const TOTAL: usize = 1536;
#[cfg(windows)]
fn at(f: &File, b: &mut [u8], o: u64, w: bool) { use std::os::windows::fs::FileExt; let n = if w { f.seek_write(b, o) } else { f.seek_read(b, o) }.unwrap(); assert_eq!(n, b.len()) }
#[cfg(unix)]
fn at(f: &File, b: &mut [u8], o: u64, w: bool) { use std::os::unix::fs::FileExt; if w { f.write_all_at(b, o) } else { f.read_exact_at(b, o) }.unwrap() }
#[cfg(windows)]
fn cpu() -> f64 { #[repr(C)] #[derive(Default)] struct F(u32, u32); #[link(name="kernel32")] unsafe extern "system" { fn GetCurrentProcess() -> isize; fn GetProcessTimes(h: isize, a: *mut F, b: *mut F, k: *mut F, u: *mut F) -> i32; }
  let (mut a, mut b, mut k, mut u) = (F::default(), F::default(), F::default(), F::default()); unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) }; ((k.1 as u64) << 32 | k.0 as u64) as f64 / 1e7 }
#[cfg(unix)]
fn cpu() -> f64 { 0.0 }
/// `run`: consecutive 1 MiB writes a thread owns, as the engine hands them out.
fn case(name: &str, threads: usize, run: usize, io: usize, write: bool, presize: bool, own: bool) {
    let dir = std::env::temp_dir(); let (src, out) = (dir.join("probe_src"), dir.join("probe_out"));
    if write { let _ = remove_file(&out); }
    let path = if write { &out } else { &src };
    let open = || if write { OpenOptions::new().write(true).create(true).truncate(false).open(path).unwrap() } else { File::open(path).unwrap() };
    let shared = open(); let (t, k) = (Instant::now(), cpu());
    if write && presize { shared.set_len((TOTAL * MB) as u64).unwrap(); }
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| for _ in 0..threads { s.spawn(|| {
        let mine = own.then(open); let f = mine.as_ref().unwrap_or(&shared); let mut b = vec![7u8; io * MB];
        loop { let r = next.fetch_add(1, Relaxed) * run; if r >= TOTAL { break }
            for i in (r..r + run).step_by(io) { at(f, &mut b, (i * MB) as u64, write); } }
    }); });
    println!("{name:<44} {threads:>2} threads: {:.2} s, system {:.2} s", t.elapsed().as_secs_f64(), cpu() - k);
}
fn main() {
    let src = std::env::temp_dir().join("probe_src"); { use std::io::Write; let mut f = File::create(&src).unwrap(); for _ in 0..TOTAL { f.write_all(&vec![1u8; MB]).unwrap(); } f.sync_all().unwrap(); }
    println!("{} cores", std::thread::available_parallelism().unwrap());
    for _ in 0..2 {
        for t in [1, 2, 4, 8] { case("write, own 8 MiB runs, size set (3.0.0)", t, 8, 1, true, true, false); }
        for t in [4, 8] { case("  same, one handle per thread", t, 8, 1, true, true, true); }
        for t in [4, 8] { case("  same, but size not set", t, 8, 1, true, false, false); }
        for t in [4, 8] { case("  same, next 1 MiB in line (nearly ordered)", t, 1, 1, true, true, false); }
        case("write in order, 1 MiB at a time", 1, 1, 1, true, true, false);
        case("write in order, 8 MiB at a time", 1, 8, 8, true, true, false);
        for t in [1, 2, 4, 8] { case("read, own 8 MiB runs, shared handle (3.0.0)", t, 8, 1, false, false, false); }
        for t in [4, 8] { case("  same, one handle per thread", t, 8, 1, false, false, true); }
        case("read in order, 8 MiB at a time", 1, 8, 8, false, false, false);
        println!();
    }
    for f in ["probe_src", "probe_out"] { let _ = remove_file(std::env::temp_dir().join(f)); }
}

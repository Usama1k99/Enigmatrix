//! Byte-for-byte agreement with files written by the original Python engine.

use std::fs;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use enigmatrix_core::*;
use sha2::{Digest, Sha256};

/// The plaintext the fixtures were made from.
fn sample(len: usize) -> Vec<u8> {
    let mut s = 0x1234567u32;
    (0..len)
        .map(|_| {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            (s >> 24) as u8
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("enigmatrix-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn golden_vectors() {
    let dir = Dir::new("golden");
    let (plain, enc, dec) = (dir.file("plain"), dir.file("enc"), dir.file("dec"));
    let mut checked = 0;
    for line in include_str!("fixtures/golden.txt").lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split(' ').collect();
        let (key, len) = (unhex(f[0]), f[1].parse().unwrap());
        let data = sample(len);

        // Matching the Python ciphertext and then decrypting it covers both directions.
        let bytes = encrypt_bytes_as(Format::V1, data.clone(), &key, None, 2).unwrap();
        assert_eq!(hex(&Sha256::digest(&bytes)), f[2], "memory, {} bytes, order {}", f[1], f[3]);
        assert!(decrypt_bytes(bytes.clone(), Secret::Key(&key), 2).unwrap() == data, "memory, {} bytes", f[1]);

        fs::write(&plain, &data).unwrap();
        for threads in [1, 3] {
            let options = Options { threads, progress: None };
            let queue = Queue::new(Limits { threads, ..Limits::default() });
            queue.add(Task::encrypt(&plain, &enc, &key, None).format(Format::V1)).unwrap();
            queue.close();
            queue.run(&|_, _| ControlFlow::Continue(()));
            assert!(fs::read(&enc).unwrap() == bytes, "file, {} bytes, {threads} threads", f[1]);
            assert_eq!(Format::V1.encrypted_size(len as u64), bytes.len() as u64);
            decrypt_file(&enc, &dec, Secret::Key(&key), options).unwrap();
            assert!(fs::read(&dec).unwrap() == data, "file, {} bytes, {threads} threads", f[1]);

            encrypt_file(&plain, &enc, &key, None, options).unwrap();
            assert_eq!(encrypted_size(len as u64), fs::metadata(&enc).unwrap().len());
            let outcome = decrypt_file(&enc, &dec, Secret::Key(&key), options).unwrap();
            assert!(outcome.verified && fs::read(&dec).unwrap() == data, "format 2, {} bytes", f[1]);
        }
        checked += 1;
    }
    assert_eq!(checked, 25);
}

#[test]
fn rsa_file_from_python() {
    let header = include_bytes!("fixtures/rsa_header.bin");
    let body = encrypt_bytes_as(Format::V1, sample(4321), b"rsa wrapped key", None, 1).unwrap();
    let file = [&header[..], &body[9..]].concat();
    for pem in [include_str!("fixtures/TEST_ONLY_private.pem"), include_str!("fixtures/TEST_ONLY_private_pkcs8.pem")] {
        let key = PrivateKey::from_pem(pem).unwrap();
        assert!(decrypt_bytes(file.clone(), Secret::PrivateKey(&key), 1).unwrap() == sample(4321));
    }
    assert!(matches!(decrypt_bytes(file, Secret::Key(b"rsa wrapped key"), 1), Err(Error::NeedsPrivateKey)));
}

#[test]
fn rsa_round_trip_and_errors() {
    let public = PublicKey::from_pem(include_str!("fixtures/TEST_ONLY_public.pem")).unwrap();
    let private = PrivateKey::from_pem(include_str!("fixtures/TEST_ONLY_private.pem")).unwrap();
    let enc = encrypt_bytes(sample(100), b"k3y!", Some(&public), 1).unwrap();
    assert!(decrypt_bytes(enc.clone(), Secret::PrivateKey(&private), 1).unwrap() == sample(100));

    let pair = KeyPair::generate(1024).unwrap();
    assert!(pair.private_pem.starts_with("-----BEGIN RSA PRIVATE KEY-----"));
    assert!(pair.public_pem.starts_with("-----BEGIN PUBLIC KEY-----"));
    assert_eq!(key_kind(&pair.private_pem), Some(KeyKind::Private));
    assert_eq!(key_kind(&pair.public_pem), Some(KeyKind::Public));
    let other = PrivateKey::from_pem(&pair.private_pem).unwrap();
    assert!(matches!(decrypt_bytes(enc, Secret::PrivateKey(&other), 1), Err(Error::WrongPrivateKey)));

    let long = [b'x'; 215]; // a 2048-bit key fits 214 bytes
    assert!(matches!(
        encrypt_bytes_as(Format::V1, vec![], &long, Some(&public), 1),
        Err(Error::KeyTooLongForRsa { max: 214 })
    ));
    assert!(PublicKey::from_pem(&pair.private_pem).is_err());
}

#[test]
fn rejects_what_is_not_encrypted() {
    let good = encrypt_bytes_as(Format::V1, sample(10), b"abcd", None, 1).unwrap();
    let mut bad_flag = good.clone();
    bad_flag[0] = 2;
    let mut bad_length = good.clone();
    bad_length[5] = 0xff;
    // An mp4 starts with zero bytes, which used to pass for an encrypted file.
    let mp4 = [&[0, 0, 0, 0x20][..], b"ftypisom", &[0; 5000]].concat();
    for bad in [vec![], vec![0], good[..good.len() - 1].to_vec(), bad_flag, bad_length, mp4] {
        assert!(matches!(decrypt_bytes(bad, Secret::Key(b"abcd"), 1), Err(Error::NotEncrypted)));
    }
}

#[test]
fn progress_and_cancel() {
    let dir = Dir::new("progress");
    let (plain, enc) = (dir.file("plain"), dir.file("enc"));
    fs::write(&plain, sample(5 * BLOCK_SIZE + 1)).unwrap();
    fs::write(&enc, b"already here").unwrap();

    let stop = |done, _| if done == 2 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) };
    let result = encrypt_file(&plain, &enc, b"abcd", None, Options { threads: 2, progress: Some(&stop) });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(fs::read(&enc).unwrap(), b"already here", "a cancelled run must not touch the old output");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2, "no temporary file left behind");

    let calls = AtomicU64::new(0);
    let count = |done, total| {
        calls.fetch_add(done, Ordering::Relaxed);
        assert_eq!(total, 6);
        ControlFlow::Continue(())
    };
    encrypt_file(&plain, &enc, b"abcd", None, Options { threads: 2, progress: Some(&count) }).unwrap();
    assert_eq!(calls.into_inner(), 1 + 2 + 3 + 4 + 5 + 6);

    // Encrypting a file onto itself is safe too.
    encrypt_file(&plain, &plain, b"abcd", None, Options::default()).unwrap();
    let back = decrypt_bytes(fs::read(&plain).unwrap(), Secret::Key(b"abcd"), 0).unwrap();
    assert!(back == sample(5 * BLOCK_SIZE + 1));
}

# Using the engine in other projects

Every way of using it reads and writes the same files.

| Your project | Use |
| --- | --- |
| Rust | [`enigmatrix-core`](#rust) |
| Python | [The `enigmatrix` module](#python) |
| A website | [The WebAssembly module](#browsers) |
| Anything that can run a program | [`enigmatrix-cli`](#command-line) |

## Rust

```toml
[dependencies]
enigmatrix-core = { git = "https://github.com/Usama1k99/Enigmatrix" }
```

```rust
use std::{ops::ControlFlow, path::Path};
use enigmatrix_core::{Options, Secret, decrypt_file, encrypt_file};

let progress = |done: u64, total: u64| {
    println!("{done}/{total} blocks");
    ControlFlow::Continue(()) // or Break(()) to cancel
};
let options = Options { threads: 0, progress: Some(&progress) }; // 0 uses every core
encrypt_file(Path::new("a.mp4"), Path::new("a.enx"), b"my key", None, options)?;
decrypt_file(Path::new("a.enx"), Path::new("b.mp4"), Secret::Key(b"my key"), options)?;
```

`encrypt_bytes` and `decrypt_bytes` work on memory. `Info::read` tells whether a file is encrypted and whether it
needs a private RSA key.

To play or stream an encrypted file without decrypting all of it, use `Cipher` directly. Any block can be decrypted
on its own: block `i` starts at `header.len() + i * BLOCK_SIZE` in the file.

## Python

```bash
pip install maturin
cd crates/python
maturin build --release
```

Install the wheel this makes in `target/wheels` with `pip`. One wheel works with Python 3.10 and newer.

```python
import enigmatrix

def progress(done, total):       # runs on the calling thread; raise here to cancel
    print(done, "/", total)

enigmatrix.encrypt_file("a.mp4", "a.enx", "my key", threads=4, progress=progress)
enigmatrix.decrypt_file("a.enx", "b.mp4", "my key")
enigmatrix.encrypt_file("a.mp4", "a.enx", "my key", public_pem=open("me_public.pem").read())
enigmatrix.decrypt_file("a.enx", "b.mp4", private_pem=open("me_private.pem").read())

data = enigmatrix.encrypt_bytes(b"...", "my key")
enigmatrix.file_info("a.enx")    # (needs_private_key, plain_size), or None if not encrypted
private_pem, public_pem = enigmatrix.generate_keypair()
```

### Enveil

Enveil calls `encrypt_file` and `decrypt_file` in `core/encryptor.py`. Replace that whole file with:

```python
"""Enigmatrix engine: a thin adapter over the native ``enigmatrix`` module."""
import enigmatrix


def _emit(signals, name, *args):
    signal = getattr(signals, name, None)
    if signal is not None:
        try:
            signal.emit(*args)
        except Exception:
            pass


def _pem(rsa_key):
    """PEM text from a PyCryptodome key object, PEM text or bytes, or None."""
    return rsa_key.export_key() if hasattr(rsa_key, "export_key") else rsa_key


def _progress(signals):
    if signals is None:
        return None

    def report(done, total):
        percent = done * 100 // total
        if done == total:
            _emit(signals, "time2")
        _emit(signals, "progress", percent)
        _emit(signals, "progress_update", percent)
        _emit(signals, "block_progress", done, total)
        _emit(signals, "nblock_update", done, total)
        _emit(signals, "terminal_progress", done, total)
    return report


def encrypt_file(input_path, output_path, raw_key, public_key=None, cores=None, signals=None):
    _emit(signals, "time1")
    enigmatrix.encrypt_file(input_path, output_path, raw_key, _pem(public_key), cores or 0, _progress(signals))
    return output_path


def decrypt_file(input_path, output_path, raw_key=None, private_key=None, cores=None, signals=None):
    _emit(signals, "time1")
    enigmatrix.decrypt_file(input_path, output_path, raw_key, _pem(private_key), cores or 0, _progress(signals))
    return output_path
```

## Browsers

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
RUSTFLAGS="-C target-feature=+simd128" cargo build -p enigmatrix-wasm --profile wasm --target wasm32-unknown-unknown
wasm-bindgen --target no-modules --out-dir pkg target/wasm32-unknown-unknown/wasm/enigmatrix_wasm.wasm
```

The `wasm-bindgen-cli` version has to match the `wasm-bindgen` version in `Cargo.lock`. The calls block, so run them
in a Web Worker:

```js
importScripts("pkg/enigmatrix_wasm.js");
await wasm_bindgen("pkg/enigmatrix_wasm_bg.wasm");

const progress = (percent, block, blocks) => postMessage({ percent });
const encrypted = wasm_bindgen.encrypt(bytes, "my key", publicPem ?? null, progress);
const plain = wasm_bindgen.decrypt(encrypted, "my key", privatePem ?? null, progress);
const [privateKey, publicKey] = wasm_bindgen.generateKeypair(4096);
```

### Encryptify

In `static/js/worker.js`, these calls replace the Python in `ENIGMATRIX_ENCRYPT`, `ENIGMATRIX_DECRYPT` and
`RSA_GENERATE`. The progress callback takes the same arguments as `pythonProgressCallback`. Text and image tools still
use Pyodide, so load it only when one of those is opened. File encryption is then ready at once.

## Command line

```bash
enigmatrix-cli encrypt -i a.mp4 -o a.enx --rsa me_public.pem --json
```

Give the key in the `ENIGMATRIX_KEY` environment variable rather than with `--key`: other programs can see arguments.
With `--json`, the result is one line, such as `{"status":"ok","output":"a.enx"}` or
`{"status":"error","message":"…"}`, and the exit code is 1 on failure.

### mpv player

`enigmatrix-cli` takes the same arguments as `u92_decrypt.py`, writes the same progress file and prints the same JSON.
In `scripts/U92-enigmatrix.lua`:

1. Where `PYTHON_EXE` and `BRIDGE_SCRIPT` are set, point `BRIDGE_SCRIPT` to `enigmatrix-cli.exe`.
2. In each `proc_args`, remove the `PYTHON_EXE,` line, so that the program runs directly.
3. Remove `not PYTHON_EXE or` from the checks before them.
4. Look for `enigmatrix-cli.exe` instead of `u92_decrypt.py` when finding the folder.

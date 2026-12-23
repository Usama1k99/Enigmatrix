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

Enveil's `core/encryptor.py` is a thin adapter over this module: it passes on RSA keys and progress. Its
`requirements.txt` installs the Windows wheel from the releases.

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

Encryptify has its own small WebAssembly build of `enigmatrix-core` in its `wasm` folder. It only transforms blocks, so it
adds about 36 KB (compressed). Headers and RSA stay in JavaScript, and so does a fallback for older browsers. To move to a
newer version, change the `tag` in `wasm/Cargo.toml`, run `cargo update` there and then `wasm/build.sh`.

A page with a content security policy needs `'wasm-unsafe-eval'` in `script-src` to run WebAssembly.

## Command line

```bash
enigmatrix-cli encrypt -i a.mp4 -o a.enx --rsa me_public.pem --json
```

Give the key in the `ENIGMATRIX_KEY` environment variable rather than with `--key`: other programs can see arguments.
With `--json`, the result is one line, such as `{"status":"ok","output":"a.enx"}` or
`{"status":"error","message":"…"}`, and the exit code is 1 on failure.

### mpv player

`scripts/U92-enigmatrix.lua` runs `enigmatrix-cli.exe` from the mpv folder and offers to download it from the releases if
it's missing. To move to a newer version, change `ENGINE_URL` and `ENGINE_SHA256` there together.

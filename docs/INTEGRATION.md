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
let options = Options { threads: 0, progress: Some(&progress) }; // 0 allows every core
encrypt_file(Path::new("a.mp4"), Path::new("a.enx"), b"my key", None, options)?;
decrypt_file(Path::new("a.enx"), Path::new("b.mp4"), Secret::Key(b"my key"), options)?;
```

`encrypt_bytes` and `decrypt_bytes` work on memory. `Info::read` tells whether a file is encrypted and whether it
needs a private RSA key.

For many files, `Queue` shares one pool of threads and one memory limit between them. Files can be added and
cancelled, and the limits changed, from any thread while it runs:

```rust
use enigmatrix_core::{Event, Limits, Queue, Secret, Task};

let queue = Queue::new(Limits { threads: 0, files: 4, memory: 200 << 20 }); // 0 means no limit of yours
let first = queue.add(Task::decrypt(Path::new("a.enx"), Path::new("a.mp4"), Secret::Key(b"my key")))?;
queue.add(Task::decrypt(Path::new("b.enx"), Path::new("b.mp4"), Secret::Key(b"my key")))?;
queue.close(); // `run` returns once every file is done
queue.run(&|id, event| {
    match event {
        Event::Progress { done, total } if id == first && done == total / 2 => queue.set_threads(2),
        Event::Finished(Err(e)) => println!("{id}: {} ({e})", e.code()),
        _ => {}
    }
    ControlFlow::Continue(()) // Break(()) on progress cancels this file
});
```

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
With `--json`, the result is one line:

```json
{"output":"/videos/a.enx","status":"ok"}
{"code":"not_encrypted","message":"This file wasn't encrypted with Enigmatrix, or it's damaged","status":"error"}
```

| Exit code | Meaning |
| --- | --- |
| 0 | Done |
| 1 | Failed; `code` says why |
| 130 | Stopped by Ctrl+C, a request to end, or a `stop` command (`code` is `cancelled`) |

`code` is one of `bad_arguments`, `input_not_found`, `password_too_short`, `password_too_long`, `needs_password`,
`needs_rsa_key`, `wrong_rsa_key`, `bad_rsa_key`, `not_encrypted`, `disk_full`, `io`, `output_in_use` and `cancelled`.
There may be more later. **A wrong password isn't an error yet**: the format can't tell, so the output is garbage.

The output appears only once it's complete. If the program is stopped or fails, it removes what it wrote, and an
older file with that name stays as it was. On Windows and Linux the system does this even if the program is killed.
On macOS, and on some network drives, a killed program can leave an `<output>.<number>.part` file.

`--cores` is the most threads to use, and `--max-memory 200M` roughly the most memory. With `--commands -`, the program obeys
`{"command":"threads","value":2}` and `{"command":"stop"}` on its standard input while it works.

### Many files

`enigmatrix-cli batch` does many files in one process. It reads one JSON command per line from standard input:

```json
{"command":"add","id":"1","mode":"decrypt","input":"/videos/a.enx","output":"/videos/a.mp4"}
{"command":"add","id":"2","mode":"encrypt","input":"/videos/b.mp4","output":"/videos/b.enx","rsa":"/keys/me_public.pem"}
{"command":"cancel","id":"1"}
{"command":"threads","value":2}
{"command":"files","value":1}
{"command":"stop"}
{"command":"close"}
```

`add` can carry its own `key` and `rsa`. Without them it uses `ENIGMATRIX_KEY` and `--rsa`. The `id` is yours to choose, and
defaults to the output path. `close`, or the end of standard input, means that no more files will come; the program ends
when the rest are done. `stop` cancels everything. It is the clean way to stop on Windows, where one program can't
easily send Ctrl+C to another.

It writes one JSON event per line:

```json
{"event":"started","id":"2"}
{"event":"progress","id":"2","percent":40}
{"event":"finished","id":"2","output":"/videos/b.enx","seconds":0.31,"status":"ok"}
{"code":"cancelled","event":"finished","id":"1","message":"Cancelled","status":"error"}
{"code":"bad_command","event":"error","message":"Unknown command \"dance\""}
{"cancelled":1,"event":"end","failed":0,"succeeded":1}
```

Every added file gets exactly one `finished`, and `end` is the last line. The exit code is 1 if a file failed, and 0 if
the others were only cancelled one by one. A file that can't start gets `finished` without `started`.

A program that can't write to a running child, such as an mpv script, can use files instead: `--commands <file>` obeys
lines as they are added to that file, and `--events <file>` writes the events there. Don't put keys in the
commands file; use `ENIGMATRIX_KEY`.

### mpv player

`scripts/U92-enigmatrix.lua` runs `enigmatrix-cli.exe` from the mpv folder and offers to download it from the releases if
it's missing. To move to a newer version, change `ENGINE_URL` and `ENGINE_SHA256` there together.

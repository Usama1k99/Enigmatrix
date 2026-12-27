# Using the engine in other projects

Every way of using it reads and writes the same files.

**Update every program that opens your files before the one that makes them.** Files are encrypted into
[format 2](FORMAT-2-DESIGN.md), which versions up to 3.2 can't open. Each way below can write format 1 instead.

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

Your own project decides how the engine is built. For full speed on processors with AVX-512, copy
[`.cargo/config.toml`](../.cargo/config.toml) into it. Without that, everything works the same, a bit slower.

```rust
use std::{ops::ControlFlow, path::Path};
use enigmatrix_core::{Options, Secret, decrypt_file, encrypt_file};

let progress = |done: u64, total: u64| {
    println!("{done}/{total} blocks");
    ControlFlow::Continue(()) // or Break(()) to cancel
};
let options = Options { threads: 0, progress: Some(&progress) }; // 0 allows every core
encrypt_file(Path::new("a.mp4"), Path::new("a.emx"), b"my key", None, options)?;
let outcome = decrypt_file(Path::new("a.emx"), Path::new("b.mp4"), Secret::Key(b"my key"), options)?;
assert!(outcome.verified); // false for files of format 1
```

A wrong key is `Error::WrongPassword` (or `WrongPasswordOrDamaged` for format 1), and damage is `Error::Damaged`. For the
old format, or to save what's left of a damaged file, use `run` with `Task::encrypt(…).format(Format::V1)` or
`Task::decrypt(…).force()`.

`encrypt_bytes` and `decrypt_bytes` work on memory. `Info::read` tells whether a file is encrypted and whether it
needs a private RSA key.

For many files, `Queue` shares one pool of threads and one memory limit between them. Files can be added and
cancelled, and the limits changed, from any thread while it runs:

```rust
use enigmatrix_core::{Event, Limits, Queue, Secret, Task};

let queue = Queue::new(Limits { threads: 0, files: 4, memory: 200 << 20 }); // 0 means no limit of yours
let first = queue.add(Task::decrypt(Path::new("a.emx"), Path::new("a.mp4"), Secret::Key(b"my key")))?;
queue.add(Task::decrypt(Path::new("b.emx"), Path::new("b.mp4"), Secret::Key(b"my key")))?;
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

To play or stream an encrypted file without decrypting all of it, use `FileCipher::decrypt` with the
file's `Info`. Any block can be checked and decrypted on its own with `process`: block `i` starts at `offset(i)` in the file
and takes `stored_len(i)` bytes there. It has `plain_len(i)` bytes of the original, from `i * block_size()`.

A block has to arrive whole before it can be checked. For files that are played over the internet, make them with
`FileCipher::encrypt_in_blocks` and smaller blocks, such as 256 KiB. Every version since 4.0.0 opens them.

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

enigmatrix.encrypt_file("a.mp4", "a.emx", "my key", threads=4, progress=progress)
enigmatrix.decrypt_file("a.emx", "b.mp4", "my key")    # True if the result is known to be right
enigmatrix.encrypt_file("a.mp4", "a.emx", public_pem=open("me_public.pem").read())
enigmatrix.decrypt_file("a.emx", "b.mp4", private_pem=open("me_private.pem").read())

data = enigmatrix.encrypt_bytes(b"...", "my key")
enigmatrix.file_info("a.emx")    # (needs_private_key, plain_size), or None if not encrypted
private_pem, public_pem = enigmatrix.generate_keypair()

try:
    enigmatrix.decrypt_file("a.emx", "b.mp4", "my key")
except enigmatrix.WrongPassword:     # both are ValueErrors too
    ...
except enigmatrix.Damaged:
    enigmatrix.decrypt_file("a.emx", "b.mp4", "my key", force=True)    # save what's left
```

`encrypt_file` and `encrypt_bytes` take `format=1` for the old format. That needs a key also with `public_pem`, and stores it
in the file.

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
const encrypted = wasm_bindgen.encrypt(bytes, "my key", null, progress);
const forSomeone = wasm_bindgen.encrypt(bytes, "", publicPem, progress); // needs no key
const plain = wasm_bindgen.decrypt(encrypted, "my key", privatePem ?? null, progress);
const [privateKey, publicKey] = wasm_bindgen.generateKeypair(4096);
```

Errors have a `code`, the same as on the [command line](#command-line). `encrypt` takes a fifth argument, `1`, for the old
format.

### Encryptify

Encryptify has its own small WebAssembly build of `enigmatrix-core` in its `wasm` folder. It only transforms blocks, so it
adds about 36 KB (compressed). Headers and RSA stay in JavaScript, and so does a fallback for older browsers. To move to a
newer version, change the `tag` in `wasm/Cargo.toml`, run `cargo update` there and then `wasm/build.sh`. That alone doesn't
add format 2, whose header, keys and tags its JavaScript doesn't know.

A page with a content security policy needs `'wasm-unsafe-eval'` in `script-src` to run WebAssembly.

## Command line

```bash
enigmatrix-cli encrypt -i a.mp4 -o a.emx --rsa me_public.pem --json
```

With `--rsa`, no key is needed: only the private RSA key opens the file. Otherwise, give the key in the `ENIGMATRIX_KEY` environment variable rather than with `--key`: other programs can see arguments.
With `--json`, the result is one line:

```json
{"output":"/videos/a.emx","status":"ok"}
{"output":"/videos/a.mp4","status":"ok","verified":true}
{"code":"wrong_password","message":"Wrong password","status":"error"}
{"block":2,"code":"damaged","message":"This file is damaged, at block 2","status":"error"}
```

| Exit code | Meaning |
| --- | --- |
| 0 | Done |
| 1 | Failed for any other reason; `code` says why |
| 3 | Wrong password (`wrong_password`) |
| 4 | The file is damaged, incomplete or was changed (`damaged`) |
| 5 | Not the private RSA key that this file needs (`wrong_rsa_key`) |
| 130 | Stopped by Ctrl+C, a request to end, or a `stop` command (`code` is `cancelled`) |

`code` is one of `bad_arguments`, `input_not_found`, `password_too_short`, `password_too_long`, `needs_password`,
`needs_rsa_key`, `wrong_password`, `wrong_rsa_key`, `bad_rsa_key`, `not_encrypted`, `damaged`, `needs_newer_version`,
`disk_full`, `io`, `output_in_use` and `cancelled`. There may be more later.

After decrypting, `verified` says whether the result is known to be right. It's `false` for files of format 1, from versions up
to 3.2. Those still notice nearly every wrong password, but not damage, except that damage to the very end also looks
like a wrong password. The one wrong password they miss is for files whose size is a multiple of 1 MiB, or up to 15 bytes
less (about 1 in 65,000).

`--force` decrypts a damaged file as far as possible. The result is `ok` with `"verified":false`, and `damaged_blocks` says
how many blocks are wrong or missing. `--format 1` encrypts into the old format. `info` tells the `format` and `block_size`
of a file.

The output appears only once it's complete. If the program is stopped or fails, it removes what it wrote, and an
older file with that name stays as it was. On Windows and Linux the system does this even if the program is killed.
On macOS, and on some network drives, a killed program can leave an `<output>.<number>.part` file.

`--cores` is the most threads to use, and `--max-memory 200M` roughly the most memory, but at least
24 MB. With `--commands -`, the program obeys
`{"command":"threads","value":2}` and `{"command":"stop"}` on its standard input while it works.

### Many files

`enigmatrix-cli batch` does many files in one process. It reads one JSON command per line from standard input:

```json
{"command":"add","id":"1","mode":"decrypt","input":"/videos/a.emx","output":"/videos/a.mp4"}
{"command":"add","id":"2","mode":"encrypt","input":"/videos/b.mp4","output":"/videos/b.emx","rsa":"/keys/me_public.pem"}
{"command":"cancel","id":"1"}
{"command":"threads","value":2}
{"command":"files","value":1}
{"command":"stop"}
{"command":"close"}
```

`add` can carry its own `key`, `rsa`, `format` (a number) and `force` (`true`). Without them it uses `ENIGMATRIX_KEY` and
the options. The `id` is yours to choose, and
defaults to the output path. `close`, or the end of standard input, means that no more files will come; the program ends
when the rest are done. `stop` cancels everything. It is the clean way to stop on Windows, where one program can't
easily send Ctrl+C to another.

It writes one JSON event per line:

```json
{"event":"started","id":"2"}
{"event":"progress","id":"2","percent":40}
{"event":"finished","id":"2","output":"/videos/b.emx","seconds":0.31,"status":"ok"}
{"event":"finished","id":"3","output":"/videos/c.mp4","seconds":0.29,"status":"ok","verified":true}
{"block":7,"code":"damaged","event":"finished","id":"4","message":"This file is damaged, at block 7","status":"error"}
{"code":"cancelled","event":"finished","id":"1","message":"Cancelled","status":"error"}
{"code":"bad_command","event":"error","message":"Unknown command \"dance\""}
{"cancelled":1,"event":"end","failed":1,"succeeded":2}
```

Every added file gets exactly one `finished`, and `end` is the last line. The exit code is 1 if a file failed, and 0 if
the others were only cancelled one by one. A file that can't start gets `finished` without `started`.

A program that can't write to a running child, such as an mpv script, can use files instead: `--commands <file>` obeys
lines as they are added to that file, and `--events <file>` writes the events there. Don't put keys in the
commands file; use `ENIGMATRIX_KEY`.

Encrypting or decrypting many small files is much faster in a batch than with one process each. Files that were
encrypted in the same batch also open faster, because the slow step from password to key is done once for all.

### mpv player

`scripts/U92-enigmatrix.lua` runs `enigmatrix-cli.exe` from the mpv folder and offers to download it from the releases if
it's missing. To move to a newer version, change `ENGINE_URL` and `ENGINE_SHA256` there together.

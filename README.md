# Enigmatrix

A fast file encryption app with a graphical panel and a built-in retro terminal, written in Rust.
The engine is a separate library, so other projects can use it too.

Files encrypted with Enigmatrix 2.7.0 and 2.8.0 decrypt exactly as before.

## Features

- **Fast.** Several blocks are processed at once with AVX2 or AVX-512, on as many cores as you allow. Many files share one pool of threads.
- **Small footprint.** Memory use doesn't grow with the size of the file.
- **Safe to interrupt.** Output appears only once it's complete. Cancelling leaves nothing behind.
- **Panel and terminal.** Drop a file on the panel, or type commands with completion, history and search.
- **RSA keys.** Lock a file with someone's public key so that only their private key opens it.

## Install

You need [Rust](https://rustup.rs) 1.95 or newer.

```bash
git clone https://github.com/Usama1k99/Enigmatrix.git
cd Enigmatrix
cargo build --release
```

This makes two programs in `target/release`:

| Program | What it is |
| --- | --- |
| `Enigmatrix` | The app. `Enigmatrix <file or folder>…` opens with those chosen. It needs OpenGL 2.0 or newer. |
| `enigmatrix-cli` | The command line, for scripts and other programs. Run it with `--help` for its options. |

To build the Windows programs on Linux, install `mingw-w64`, then:

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

## Use

In the panel, choose a file, type or generate a key, and press **Encrypt** or **Decrypt**.
Choose or drop several files or a folder to do them all in one go. Each result goes next to its file, or into a
folder you pick, and never replaces a file.
To use an RSA key, press **Choose key…** and pick its file, or set a folder to list all its keys.
In the terminal, start with `help`. Some examples:

```text
encrypt video.mp4 video.enx "my key"
decrypt video.enx video.mp4 "my key"
encrypt photos vault "my key" --recursive
decrypt *.enx . "my key"
benchmark 4
```

| Shortcut | Does |
| --- | --- |
| Ctrl+O | Choose a file |
| Ctrl+E, Ctrl+D | Encrypt, decrypt |
| Ctrl+T | Show or hide the panel |
| Ctrl+K | Go to the terminal prompt |
| Tab, ↑, Ctrl+R | Complete, recall, search the history |
| Ctrl+C | Copy the selection, or cancel what's running |

Settings are in `config.json` next to the program, or in your user settings folder if that can't be written.
Keys are never saved there: a command that has one is remembered as `<key>`.

## Projects using the engine

[Using the engine in other projects](docs/INTEGRATION.md) covers Rust, Python, browsers and the command line.

| Folder | What it is |
| --- | --- |
| `crates/core` | The engine |
| `crates/gui` | The app |
| `crates/cli` | The command line |
| `crates/python` | Python module |
| `crates/wasm` | WebAssembly module |

## Security

The format is described in [Encryption Algorithm](Encryption%20Algorithm.md). It is a home-made cipher that
hasn't been reviewed by cryptographers. In particular:

- A wrong key isn't detected. It gives a file of noise.
- Changes made to an encrypted file aren't detected either.
- Every file encrypted with the same key uses the same subkeys. Use a different key for each file you care about.
- Keys aren't slowed down against guessing, so use a long, random one. The panel can generate it.

## Contributing

Issues and pull requests are welcome. Before sending one, run:

```bash
cargo test && cargo clippy --workspace --all-targets && cargo fmt --all --check
```

## License

[MIT](LICENSE). The fonts in `crates/gui/assets/fonts` have [their own license](crates/gui/assets/fonts/OFL.txt).

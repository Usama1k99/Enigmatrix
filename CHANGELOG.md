# Changelog

---

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),  
and this project adheres to [Semantic Versioning](https://semver.org/).

---
## [4.2.0] - 2026-12-27

For programs that use the engine. The app, the command line and the file format are unchanged.

### Added

* Rust library: `FileCipher::encrypt_in_blocks` makes files with another block size, for playing them over slow connections. Every version since 4.0.0 opens them.

## [4.1.0] - 2026-12-24

Faster on newer processors, and more files at a time in the app. The file format is unchanged.

### Changed

* **Faster on processors with AVX-512**, such as Ryzen 7000 and 9000: files in memory take about 20% less time, and 40% less CPU time. The program checks the processor itself, and nothing changes on others.
* **The app works on as many files at a time as it may use cores**, instead of always 4. The number is shown before a run in the terminal. `prefer --cores` changes both.

## [4.0.0] - 2026-12-23

**A new file format: safer, faster, and without padding.** Older files still decrypt. Older versions can't open the new
ones, and say so; use `--format 1` for files that they have to open.

### Added

* **A wrong password is an error** instead of a file of garbage, before anything is written. This also works for nearly all older files.
* **Damage is noticed**, down to the block: changed bytes, missing or added parts, and blocks moved or taken from another file.
* Exit codes for scripts: 3 for a wrong password, 4 for a damaged file, 5 for the wrong RSA key.
* `--json` says whether the result is `verified`. For older files it can't be, so it's `false`.
* `--force` saves what's left of a damaged file.
* `--format 1` encrypts into the old format.
* Python raises `WrongPassword` and `Damaged`, and the errors in browsers have a `code`.
* All of this also works for many files at once in the app: `--format`, `--force`, and RSA keys without a password. Damaged files are listed, and never encrypted again by mistake.

### Changed

* **Every file has its own progress bar** when there are many. In the terminal, the bar for all of them stays at the bottom. The panel shows it with the files being worked on.
* **Encrypted files are named `.emx`** instead of `.enx`. Files named `.enx` still open, as the name makes no difference.
* **ChaCha20 replaces the home-made cipher**, which is only used for the old format now. [Encryption Algorithm Explained](Encryption%20Algorithm%20Explained.md) tells why.
* **Faster**: large files take about half the time on processors with AVX2, and up to 30% less on those with AVX-512, where one thread can be about the same as before. In browsers it's three times as fast.
* **No padding.** Files grow by about 100 bytes and 16 bytes per MiB, instead of up to 1 MiB.
* **Guessing passwords is much slower**: each try takes about 17 ms and 19 MB of memory. So does opening a file. Many small files that weren't encrypted in one batch take longer to open because of this.
* Files with the same password no longer have anything in common.
* **RSA files no longer hold your password**, but a random key. Encrypting with an RSA key needs no password any more.
* `--max-memory` can't go below about 24 MB.
* Rust library: `decrypt_file` returns an `Outcome`, and `FileCipher` replaces `frame`, `unframe` and `Secret::cipher`.
* The app's icon is sharp at every size.
* `info --json` also gives the `format` and `block_size`.

## [3.2.0] - 2026-12-23

A faster engine on Windows, many files at once in the app and on the command line, and a new title bar. The file format is unchanged.

### Added

* **Encrypt or decrypt many files at once** in the app. Choose or drop several files or whole folders in the panel, or give the terminal a folder or a pattern: `encrypt photos vault "my key" --recursive`, `decrypt *.enx . "my key"`.
* Two progress bars for them: one for the current file and one for all files. Both stay on the same lines from the first file to the last.
* With many files nothing is ever replaced, files that don't need the work are skipped, and one that fails doesn't stop the others. After cancelling, finished files stay.
* **Many files in one process** with `enigmatrix-cli batch`, sharing threads and memory. Files can be added and cancelled while it runs, and each reports its own progress and result. `Queue` does the same in the Rust library.
* **Change the number of threads while it runs**, also for a single file, with `--commands`.
* `--max-memory` limits the memory used.
* Errors in `--json` output have a `code` that programs can test, next to the message.
* **A title bar of our own** in the app's style, with minimize, maximize and close on the right in Mac colours. Drag it to move the window, or double-click it to maximize.
* Rounded window corners on Windows 11.

### Changed

* **More threads no longer make Windows slower.** Blocks written out of order made Windows fill the gaps with zeros first, so 8 threads took twice as long as one. They are now written in order.
* `--cores` is an upper limit. Fewer threads run when the disk is what limits the speed, and never more than the computer has cores.
* After Ctrl+C the exit code is 130, and `--json` reports `cancelled`.
* Pop-up alerts go away after 2 seconds, even with the pointer over them.

### Fixed

* **Stopping leaves nothing behind.** The unfinished output is removed after Ctrl+C or a request to end. On Windows and Linux the system removes it even if the program is killed.
* The saved fullscreen mode is used when the app starts.

## [3.1.0] - 2026-12-23

A clearer side panel. The engine and the file format are unchanged.

### Added

* **Remove the chosen file** with the ✕ on its card. The key and the RSA selection stay.
* **Choose an RSA key from anywhere** with **Choose key…**, with or without an RSA folder. Keys from the folder stay listed beside it.
* The panel says straight away when the selected RSA key is the wrong kind for the file, or isn't needed.
* A button to go back to the suggested name after choosing another place to save.

### Changed

* **Save as** is now a card of its own, with the full file name in larger text and the folder under it. It also warns when an existing file will be replaced.
* The confirmation shows the folder the result goes to.
* Tighter, evenly aligned spacing, so more fits in a small window.
* **Reset** is now **Reset all**, and is only available when there's something to clear.

## [3.0.0] - 2026-12-23

Rewritten in Rust. Files encrypted with 2.7.0 and 2.8.0 decrypt exactly as before.

### Fixed

* **Keys in the saved command history**
  Commands that were queued, or that had a mistake in them, were saved in `config.json` with the key readable. Keys are now replaced with `<key>`, or the command isn't saved. If you used the terminal before, check `command_history` in your old `config.json`.

* **Videos mistaken for encrypted files**
  Any file starting with a 0 or 1 byte, such as most MP4s, was taken for an encrypted one. The whole header and the size are now checked.

### Added

* **Engine library** (`crates/core`) for other Rust projects, with a Python module, a WebAssembly module and a command line. See `docs/INTEGRATION.md`.
* Encryption, decryption and benchmarks can be cancelled, from the panel or with Ctrl+C.
* `Enigmatrix <file>` opens the app with that file chosen.

### Changed

* Encryption and decryption are many times faster and use half the memory or less.
* The app is one program of a few megabytes. Python and Qt are no longer needed.
* Output is written to a temporary file and renamed when complete, so a failed or cancelled run leaves no partial file and doesn't damage an existing one.
* Benchmarks are saved under a new name in `config.json`, because the old times no longer apply. All other settings carry over.
* Private RSA keys are saved readable only by you on Linux and macOS.

### Removed

* The Python application.

---
## [2.8.0] - 2026-12-23

### Fixed

* **Data Loss When Decrypting Some Files**
  Files whose size is an exact multiple of 1 MiB (1,048,576 bytes) lost their last 1 MiB when decrypted. Encrypted files were always complete, so decrypting them again with this version gives the whole file. The file format is unchanged.

---
## [2.7.0] - 2026-02-01

### Fixed

* **Deterministic Subkey Derivation for Parallel Encryption**
  Fixed a flaw where subkeys were consumed from a shared sequential generator during multi-threaded encryption/decryption, leading to non-deterministic behavior. Subkeys are now derived deterministically from `(primary_hash, raw_key, block_index)`, making encryption and decryption thread-safe and scheduling-independent.


* **Global PRNG State Contamination**
  Replaced usage of the global `random` module with isolated `random.Random(seed)` instances for operation ordering and permutations, ensuring deterministic behavior.

### Changed

* **Key Derivation Architecture**
  Transitioned from a stateful, sequential key-expansion stream to a stateless, index-addressable key derivation function suitable for parallel processing. Legacy sequential key-expansion utilities remain available but are no longer used in the file encryption/decryption path.

---
## [2.6.1] - 2025-08-02

### Fixed

* **GUI Crash on Encryption/Decryption Operations**

  * Fixed a fatal bug where encryption and decryption via GUI buttons would crash due to mismatched `ParallelWorker` function signatures. The new worker threading model now correctly routes `signals` to wrapped functions using lambdas.
* **RSA Key Generation Stability**

  * Updated RSA key generation thread logic to align with the updated `ParallelWorker` interface, ensuring consistent behavior across GUI-triggered operations.

---
## [2.6.0] - 2025-05-01

### Added
- **Overflow and Size Limit Detection in Evaluator**
  - The terminal now gracefully handles math expressions that exceed integer size limits, displaying clear error messages for both `OverflowError` and system string conversion limits.
- **New `test` Command for Developers**
  - A built-in command that dumps received arguments and keyword arguments in formatted JSON—handy for debugging and inspecting command input.
- **Internal `_pvt_empty_cmd` Command**
  - Adds a silent, no-output command that can be triggered for UI refreshes or scripted flows requiring a terminal prompt reset.
- **Simulated Keypress and Scroll Enforcement**
  - The terminal now forces scroll-to-bottom more reliably using a simulated backspace keypress and cursor movement.

### Improvements
- **Better Handling of `--` Argument Parsing**
  - Throws an error when invalid flags like `--` (without a key) are passed, improving user feedback and command input validation.
- **Quote Handling in User Input**
  - Detects unclosed quotes (e.g. `echo "Hello`) and returns a helpful error instead of failing silently—prevents malformed commands from breaking execution flow.
- **Stricter Eval Protection**
  - Reworked the `safe_eval` flow to filter out unsafe or malformed expressions more reliably, reducing edge-case crashes.

### Changed
- **Unified Terminal Update Signal**
  - Refactored terminal signals: `update_terminal` now sends plain text, while `update_terminal_full` supports `(text, add_prompt)` format—improves flexibility across different command contexts.
- **RSA Directory Detection Logic**
  - Now uses a centralized function (`get_rsa_directory`) to check validity and existence of the RSA folder, removing redundant config access patterns.
- **Parallel Worker Confirmation Handling**
  - Workers invoked from the terminal emit a `confirmed(True)` signal after finishing, even if a prompt was not directly expected—improves consistency in UI workflows.

### Fixed
- **Terminal No Longer Leaves Cursor Mid-Text**
  - Cursor forcefully returns to the start after updates, preventing awkward scroll lock or misplaced focus.
- **Crash Fix for Empty or Corrupt RSA Config**
  - Resolved issue where an unset or invalid `rsa_directory` key could cause a silent crash on app startup.
- **Safer Command Parsing**
  - Command parser now explicitly checks for malformed `--` flags and unterminated quotes, preventing misinterpretation or incorrect keyword arguments.

---
## [2.5.0] - 2025-03-22
### Added
- **Massive Memory Optimization for Encryption/Decryption** 
  - Now uses a memory-efficient streaming approach, keeping RAM usage minimal regardless of file size.
- **Improved Thread Management** 
  - Threads dynamically load and process blocks without unnecessary memory buildup.
- **Configuration Display in Terminal (`info --config`)**  
  - Users can now view the stored configuration settings in a readable JSON format.

### Improvements
- Displayed (Admin) in the title bar when Enigmatrix is launched with administrative privileges.
- **Added Block Processing Count** 
  - Users can now see the number of processed blocks alongside the progress bar for better real-time feedback.
- **Enhanced Help Fallback Handling**  
  - Provides clearer guidance when a command is used incorrectly. 
  
### Changed
- **Actual Progress Tracking for Encryption & Decryption** 
  - The progress bar now updates based on real-time block processing instead of estimated time.
- **Refactored `set-preference` Command**  
  - Now supports setting core count (`--cores <num>`), with validation against system limits.  
- **Help Text Updates**  
  - Updated help descriptions to reflect new features and improvements. 
  
### Fixed
- **Improved Help Command Formatting** 
  - Enhanced text layout for better readability.  
- **Enhanced Help Fallback Handling**
  - Provides clearer guidance when a command is used incorrectly.  
- **Better Parameter Handling in `encrypt` and `decrypt` Commands** – Prevents crashes when users provide `--parameter` without a value.
  - **Crash Fix for Missing or Invalid Paths in Terminal Commands** – Ensures `os.path` does not receive `None` or `bool` values.

---
## [2.0] - 2025-03-16
### Added
- **ParallelWorker for GUI & Terminal Commands** – All heavy operations now run in background threads.
- **Progress Bar for GUI & Terminal** – Real-time progress tracking for encryption, decryption, and benchmarks.
- **Auto Benchmark on First Launch** – Runs `benchmark` automatically to estimate encryption time.
- **Estimated Time Calculation** – Encryption/decryption commands now display estimated time before execution.
- **Aliases Command** – Displays all aliases for a given command.

### Changed
- **GUI Responsiveness Improved** – GUI no longer freezes during encryption, decryption, or benchmarking.
- **Tree Command Enhancement** – Added custom depth limit for better control.
- **Echo Command Improvement** – Now safely evaluates expressions if provided.
- **Help Command Improved** – Better formatting and clarity in command descriptions.

### Fixed
- **Admin Mode in Bundled `.exe`** – Now properly launches with admin privileges.
- **Minor Bug Fixes** – Various small fixes for stability.

---
## [1.10] - 2025-03-11
### Added
- Implemented **benchmark command** (`benchmark`), allowing users to test encryption speed.
- **Terminal interaction improvements**:
  - Users can now move the cursor within their input.
  - Users cannot delete past terminal output.
- Added **info command** (`info`):
  - Displays Enigmatrix version and CPU cores used.
- Added help commands for `echo` command and `#` comment

### Changed
- Improved `help` command output formatting for better readability.
- Optimized terminal rendering performance.

### Fixed
- **"cd" command now properly handles paths**:
  - Previously changed the system working directory (`os.chdir`), causing path issues.
  - Now correctly **stores** the current directory without affecting OS paths.

---

## **[1.00] - 2025-03-04** *(Initial Release)*  

### **Added**  
- **Encryption & Decryption** functionality for secure file protection.  
- **Terminal Command System** to perform operations via command-line interface.  
- **RSA Key Management**:  
  - Generate RSA key pairs.  
  - Select and set an RSA directory.  
  - Use RSA encryption for key security.  
- **Graphical User Interface (GUI)** with:  
  - File selection and encryption/decryption controls.  
  - Retro-style terminal for command execution.  
  - RSA key selection panel with dynamically listed keys.  
- **Configurable Preferences**:  
  - Set UI mode (`terminal` or `gui`).  
  - Change window size (`fullscreen`, `maximize`, `normal`, `small`).  
- **Tree Command** to display directory structure in the terminal.  
- **Command History Navigation** using `Up` and `Down` arrow keys.  
- **Help System** for listing available commands and their usage.  

---
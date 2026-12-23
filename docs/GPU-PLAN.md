# GPU acceleration: plan for version 4.0

**Status:** proposal. Nothing here is built. It replaces the plan for version 3, whose cipher was slower and very different.

## Short answer

**Not worth building.** Version 4 encrypts so fast on the CPU that a GPU has almost nothing left to save.

| Question | Answer |
| --- | --- |
| Most that **any** GPU could gain on a large file, with 4 threads (measured) | **1.2 to 1.3×**, and only if the file is already in memory |
| On a SATA SSD or a hard disk | **Nothing.** The drive is several times slower than the encryption |
| 200 small files | At most 1.2×. The time goes to the password step, not to encryption |
| A cheaper way to about the same gain | **Yes**: turn on AVX-512 for ChaCha20. One build option instead of a GPU engine |

## What changed since the old plan

| | Version 3 | Version 4 |
| --- | --- | --- |
| Slowest part | Subkeys: 16,384 hashes in a row for each block | Nothing stands out |
| Encryption and tags, one core | 0.55 GB/s (AVX2), 1.1 GB/s (AVX-512) | 1.3 GB/s (AVX2), 1.6 GB/s (AVX-512) |
| What a GPU would do | Only make subkeys. The file never left the CPU | Get the whole file, encrypt it and send it back |
| Best case in the plan | 2 to 3× on files of 10 GB and more | 1.3× |

The cipher now suits a GPU much better: ChaCha20 has no long chains, so even one block splits into thousands of
independent pieces. But the CPU gained from the same change, and now copying the file to the card and back
costs about as much as encrypting it.

## How much could be saved at most

To find the limit, a test build of 4.0 **skipped encryption and tags completely**. It only reads and writes. No GPU can be
faster than that, because it would have to do the same and more.

1 GB in memory, 4 cores with AVX-512 on Linux, median of 7 runs:

| | Now | With AVX-512 ChaCha20 | Encryption takes no time (the limit) |
| --- | ---: | ---: | ---: |
| Decrypt, 4 threads | 0.33 s | **0.26 s** | 0.25 s |
| Encrypt, 4 threads | 0.34 s | **0.26 s** | 0.26 s |
| Decrypt, 1 thread | 1.12 s | 0.78 s | 0.36 s |
| Encrypt, 1 thread | 1.07 s | 0.81 s | 0.39 s |
| Decrypt 10 × 100 MB, batch | 0.38 s | 0.31 s | 0.19 s |
| Decrypt 200 × 3 MB, batch | 1.29 s | not measured | 1.05 s |

- **With 4 threads, the AVX-512 option already reaches the limit** for one large file. A GPU couldn't add anything.
- The one-thread rows have more room, but the answer there is to use more threads. That is the default.
- For many files of medium size the limit is 2×. A real GPU would lose much of that to copying.

## On your PC

Ryzen 5 7600X, 6 cores with AVX-512, two SATA SSDs. The first three rows come from [Benchmarks](BENCHMARKS.md):

| Part of the work | Speed |
| --- | --- |
| Encryption, one core (2 GB in 0.72 s of CPU time) | about 3 GB/s |
| Decrypting a 2 GB file that is already in memory, all in all | 1.4 GB/s |
| Encrypting a 512 MB file that is already in memory, all in all | 2.8 GB/s |
| Reading from a SATA SSD | at most about 0.54 GB/s |
| Writing to a SATA SSD | at most about 0.5 GB/s, and [below 0.1 GB/s](https://www.tomshardware.com/reviews/crucial-bx500-ssd%2C5377-5.html) on a BX500 after about 48 GB without a break |

**One core encrypts about 5 times faster than your drives can read.** So for files that aren't in memory yet:

| File on a SATA SSD | Time the drive needs at least | CPU time for encryption, on all cores together | Gain from a GPU |
| --- | ---: | ---: | ---: |
| 1 GB | 1.9 s | 0.35 s | none |
| 10 GB | 19 s | 3.4 s | none |
| 50 GB | 93 s | 17 s | none |

The CPU encrypts while the drive reads, so the two columns don't add up: the CPU mostly waits.
**A faster drive would help you far more than a graphics card.** An NVMe SSD at 5 GB/s or more would make the first column
about ten times smaller.

## With faster drives

Estimates for 10 GB on 6 cores with AVX-512. "Now" and "limit" assume that files run as fast as in the tests above.

| Drive | Now | AVX-512 ChaCha20 | Limit for any GPU |
| --- | ---: | ---: | ---: |
| SATA, 0.54 GB/s | 19 s | 19 s | 19 s |
| NVMe, 3 GB/s | 3.5 s | 3.3 s | 3.3 s |
| NVMe, 7 GB/s | 3.5 s | 2.6 s | 2.5 s |

## Could the GPU itself do it?

Easily. The card is not the problem, the way there and back is.

| Step | Speed | Source |
| --- | --- | --- |
| ChaCha20 on a card, data already there | up to 211 GB/s | [Published paper](https://wenku.csdn.net/doc/5zn9ez2dj2), card not named in the summary |
| ChaCha20 and BLAKE3 on an RTX 3060 | about 100 GB/s | Estimate: 28 operations per byte, at half of the card's theoretical speed |
| PCIe 4.0 x16, each way | about 25 GB/s | [Typical value](https://forums.developer.nvidia.com/t/question-about-pci-e-transfer-throughput/328759) |
| A whole program with ChaCha20 on an RTX 5060 Ti, copying included | **3.2 to 3.6 GB/s** | [Measured by a Bitcoin developer](https://groups.google.com/g/bitcoindev/c/SZZftdsfFNs), for a different use |
| Encryption and tags on 4 CPU cores, in memory | **5.4 to 6.3 GB/s** | Measured here |
| The same with AVX-512 ChaCha20 | **8.5 to 9 GB/s** | Measured here |

The small graphics unit inside a Ryzen 7600X doesn't help either. By the same estimate it reaches about 5 GB/s at best, less than
the CPU next to it, and uses the same memory.

**The password step doesn't suit a GPU.** Argon2id was designed that way: each password needs 19 MB and
has to be worked through in order. One password would take longer on a GPU than on the CPU.

## Better ways to spend the effort

| | Gain | Effort | Risk |
| --- | --- | --- | --- |
| **1. AVX-512 for ChaCha20** | One thread 1.3 to 1.4×, 4 threads 1.25×, a third to nearly half less CPU time. Only on processors with AVX-512, such as Ryzen 7000 and 9000 | One build option, `--cfg chacha20_avx512`, in the release build | Low. Checks the processor itself and uses AVX2 otherwise. A file made without it opened with it. But the library leaves it off by default, so it needs the full tests |
| **2. More passwords at once** | For many small files that were encrypted separately. The engine does at most 4 at a time, and your PC has 6 cores: perhaps 1.3× | Small | 19 MB more memory for each |
| **3. A GPU engine** | At most 1.3× on large files in memory. None on SATA drives | Weeks, and then drivers to support | See below |

## If you still want a GPU version

1. **`crates/gpu`**, a separate crate with `wgpu` (Vulkan), so that the engine, Enveil, Encryptify and the mpv player stay small without it.
2. **The whole block goes to the card**: ChaCha20 and BLAKE3 run there, on batches of 64 to 256 blocks. While one batch
   is computed, the next one is sent and the last one comes back.
3. **The CPU keeps working too**, on blocks from the same list, and takes over if the card or its driver fails.
4. **The file format stays the same.** Files are identical, whichever of the two made them.
5. **Only used if it helps**: dedicated cards, files over 1 GB, and only if a short test shows that it's faster.

| Step | What | Continue only if |
| --- | --- | --- |
| 1 | A test program: encrypt 10 GB in memory on the GPU, copying included. 2 to 3 days | At least 2× the CPU **with** AVX-512, so about 18 GB/s for 4 cores |
| 2 | `crates/gpu` with wiping, limits and fallback | Every file is identical to the CPU's |
| 3 | Sharing the work between both | Never more than 5% slower at any size |
| 4 | Settings, documentation, release | Works on real NVIDIA, AMD and Intel cards |

I expect it to stop at step 1.

**What it would cost**

| | Now | With a GPU (estimate) |
| --- | --- | --- |
| Memory for a large file | 23 MB | 0.3 to 0.6 GB, and as much on the card |
| Size of the app | One small exe | About 6 MB more |
| Start | At once | About 0.25 s for the card |
| **Your file and its key** | **Only in main memory** | **Also in the card's memory.** They'd be wiped after use, but a crash could leave them there |
| Testing | Automatic, on every change | Needs real cards, which the build servers don't have |

The last two are new disadvantages. The old plan never sent the file's contents or key to the card.

## When it would make sense

- Your data is **already on the card**, for example in a video or AI program.
- A server encrypts large amounts of data **in memory**, over PCIe 5.0, and its CPU is busy with other things.

None of your projects does this at the moment: the app, mpv and Enveil work with files, and Encryptify runs in browsers.

## Recommendation

1. **Don't build the GPU version.**
2. **Try AVX-512 for ChaCha20** in the next small release. It gives about the same gain, without any of the costs.
3. **Look at this again** if you get an NVMe drive of 10 GB/s or more and large files still take too long.

## What is measured and what isn't

- **Measured:** the tables under "How much could be saved at most", and the CPU speeds. The machine has 4 cores of an Intel Xeon with
  AVX-512, and files were kept in memory. Small differences, such as 0.25 and 0.26 s, are noise.
- **Your PC:** its speeds are from [Benchmarks](BENCHMARKS.md). The times for files on the SATA drives are calculated from
  the drives' rated speed. The AVX-512 option hasn't been tested on your Ryzen.
- **Estimated:** everything about GPUs. No card was available here.

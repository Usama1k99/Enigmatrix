# GPU acceleration: plan and estimates

**Status:** proposal. Nothing here is built yet.

## Short answer

Yes, a dedicated GPU can make Enigmatrix faster, but only for **files of several GB on a fast NVMe SSD**.

- **10 GB or more, 6 GB/s SSD:** about 1.4 to 3.3 times faster.
- **1 GB:** about the same, up to 1.4 times faster on a 4-core CPU.
- **100 MB, or any file on a SATA SSD or hard disk:** no gain.

The Rust version is already close to the speed of most SSDs, so there's little time left to save.

**Recommendation:** build only step 1 below, a small speed test. Run it on a PC with a dedicated GPU, and continue only
if it shows a real gain.

Encrypted files would stay exactly the same, whichever of the CPU or GPU made them.

## Where the time goes today

Measured per CPU core on the 4-core test machine, on 1 MiB blocks:

| Work | AVX2 (most PCs) | AVX-512 |
| --- | --- | --- |
| Making the subkeys (SHA-512) | 85% of the time | 69% |
| XOR, modular arithmetic and swaps | 15% | 31% |
| **Speed, both together** | **0.55 GB/s per core** | **1.1 GB/s per core** |

So the GPU should make the subkeys. The CPU can do the rest at 3.9 GB/s per core.

## Why a GPU doesn't help small files

Each block's subkey is a chain of 16,384 hashes, and each hash needs the one before it. A GPU can't speed up one chain.
It can only run hundreds of chains side by side.

One chain takes about 0.06 to 0.12 s on a GPU, so **a batch of 1 block takes as long as a batch of 500**. In that time,
an 8-core CPU has already finished a 250 to 500 MB file. Starting the GPU adds about 0.25 s more.

Changing the chain would remove this limit, but would also change the file format, so old files wouldn't open.

## Estimated performance

**The GPU numbers are calculated, not measured**, because the test machine has no GPU. The CPU numbers are
calculated from measured per-core speeds. Ranges go from cautious to expected.

### Real files

For CPUs with AVX2, RTX 3060 class GPU. A faster card changes little here, because the SSD or CPU is the limit.

| SSD | File | 4 cores, now | 4 cores + GPU | 8 cores, now | 8 cores + GPU |
| --- | --- | --- | --- | --- | --- |
| NVMe, 6 GB/s | 100 MB | 0.06 s | 0.06 s | 0.03 s | 0.03 s |
| | 1 GB | 0.56 s | 0.45–0.56 s | 0.28 s | 0.28 s |
| | 10 GB | 5.6 s | 2.0–2.6 s (**2.2–2.8×**) | 2.8 s | 1.8–2.0 s (**1.4–1.5×**) |
| | 50 GB | 28 s | 8.7–10.7 s (**2.6–3.2×**) | 14 s | 8.5–8.7 s (**1.6×**) |
| NVMe, 3 GB/s | 1 GB | 0.56 s | 0.49–0.56 s | 0.33 s | 0.33 s |
| | 10 GB | 5.6 s | 3.5–3.7 s (**1.5–1.6×**) | 3.3 s | 3.3 s |
| | 50 GB | 28 s | 17 s (**1.7×**) | 17 s | 17 s |
| SATA SSD, 0.5 GB/s | 10 GB | 20 s | 20 s | 20 s | 20 s |

This assumes the SSD can read and write at full speed at the same time. Many slow down during long writes, which makes
the GPU's gain smaller.

CPUs with AVX-512, such as Ryzen 7000 and 9000, are about twice as fast per core. With 8 cores they should reach about
6 GB/s on files without a GPU, so a GPU would add almost nothing.

### In memory, without a disk

This shows the difference between cards. It matters for other projects that use the engine on data in memory.

| Data | 8 cores, now | + RTX 3060 | + RX 6700 XT | + RTX 4090 |
| --- | --- | --- | --- | --- |
| 1 GB | 0.23 s | 0.23 s | 0.23 s | 0.23 s |
| 10 GB | 2.3 s | 1.1–1.6 s (1.4–2.1×) | 0.8–1.3 s (1.8–3×) | 1.0–1.5 s (1.5–2.3×) |
| 50 GB | 11.4 s | 4.4–6.5 s (1.8–2.6×) | 2.7–4.5 s (2.6–4.2×) | 3.9–6.0 s (1.9–2.9×) |

The RTX 4090 isn't ahead because the length of one chain is the limit, not the number of cores on the card. The time for
one chain is the least certain number here, above all on NVIDIA cards.

### Costs

| | Now | With GPU |
| --- | --- | --- |
| Memory while running | 23 MB (AVX2) or 39 MB (AVX-512) on 4 cores | about 0.3 to 1 GB of RAM, and as much video memory |
| Windows exe | 7.4 MB | about 13 MB |

The GPU would also use more power, but would leave the CPU freer for other programs on large files.

## Design

1. **The GPU is one more worker.** CPU threads already take blocks from a shared list. The GPU would take large batches
   from the same list, so the CPU works from the first moment and never waits for the GPU to start.
2. **The GPU only makes subkeys.** The CPU combines them with the file. This needs one small shader, and the file's
   contents never go to the video card. Moving all the work to the GPU could come later, but SSDs are too slow for it
   to matter.
3. **Dedicated GPUs only.** `wgpu` reports whether a card is dedicated or integrated. Integrated ones are skipped.
4. **It's used only when it helps.** Files under about 2 GB stay on the CPU. A short test on the first large file
   measures both, and the GPU is left off if it isn't faster.
5. **It falls back to the CPU.** If there's no suitable card, the driver fails or video memory runs out, the CPU does
   those blocks. The result is the same.
6. **Vulkan through `wgpu`.** One shader covers NVIDIA, AMD and Intel cards on Windows and Linux.
7. **Its own crate, `crates/gpu`.** The core stays small, and Encryptify, Enveil and the mpv player only get the GPU
   code if they ask for it. Browsers don't offer the 64-bit numbers the shader uses, so Enveil's web version would
   stay on the CPU.

## Steps

| Step | What | Continue if |
| --- | --- | --- |
| 1 | Speed test: a small program that makes subkeys on the GPU, checks them against the CPU and prints both speeds | At least 1.5× faster on a 10 GB file, estimated from its result |
| 2 | `crates/gpu`: batches, video memory limits, fallback, wiping subkeys from memory after use | Output matches the CPU for all test files |
| 3 | Share work between CPU and GPU in the file code | Never more than 5% slower than CPU only, at any size |
| 4 | Setting in the app (Automatic / CPU only), `--gpu` option in the command line, GPU line in the benchmark | Works on real NVIDIA and AMD cards |
| 5 | Changelog, integration guide, release as 3.1.0 | |

## Risks

- **Real cards may be slower than estimated.** That's why step 1 comes first.
- **Windows resets a GPU that is busy for more than
  [2 seconds](https://learn.microsoft.com/windows-hardware/drivers/display/timeout-detection-and-recovery).** Work
  would be sent in much shorter pieces.
- **Subkeys would be in video memory.** They'd be overwritten after use, but a crash could leave them there.
- **Drivers differ.** Every new GPU and driver would first have to reproduce a known subkey before it's used.
- **Testing needs real cards.** The build servers have none.

## How the estimates were made

**Tested**
- A first version of the shader ran on a software GPU. All 8 test subkeys were **identical** to the CPU's.
- AMD's open-source Linux driver compiled it for the RX 6700 XT: about 6,400 instructions and 8,700 cycles per hash,
  which gives 0.057 s per chain at 2.5 GHz.

**Assumed**
- Hash speed: 70% of published hashcat SHA-512 results, or 50% for the cautious end. They are 994 MH/s for the
  [RTX 3060 and 1,464 MH/s for the RX 6700 XT](https://www.hwcooling.net/wp-content/uploads/2024/02/sparkle-arc-a580-orc-g267.html),
  and [7,483 MH/s for the RTX 4090](https://gist.github.com/Chick3nman/32e662a5bb63bc4f51b847bb422222fd).
- Time per chain on NVIDIA: 0.10 to 0.12 s. This is a guess from the card's design. The cautious end doubles the time
  for every card.
- Transfer from the card: 24 GB/s, just under the
  [25 GB/s typical of PCIe 4.0 x16](https://forums.developer.nvidia.com/t/question-about-pci-e-transfer-throughput/328759), or 12 GB/s for the cautious
  end.
- GPU start-up: 0.25 s, or 0.5 s for the cautious end.
- CPU speed grows evenly with cores. That held from 1 to 4 cores; 8 is assumed.
- Batches of 256 to 1,024 blocks, whichever is fastest.

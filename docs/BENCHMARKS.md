# Benchmarks

The speed of each version, so that a new one can be compared without running the old ones again. Newest first.

## How to add a version

Run these with a release build, one after another and with nothing heavy open. Give only the new version, add its rows to
the tables, and write down the computer if it's another one.

```powershell
python crates\cli\bench.py --mb 512 --threads 1,4,0 --rounds 9 <version>=<enigmatrix-cli.exe>
python crates\cli\bench.py --mb 512 --encrypt --threads 1,4,0 --rounds 9 --folder D:\somewhere <version>=<enigmatrix-cli.exe>
python crates\cli\bench.py --batch 10x200 <version>=<enigmatrix-cli.exe>
python crates\cli\bench.py --batch 200x3 <version>=<enigmatrix-cli.exe>
```

- Each number is the median of several runs. "Slowest" is the slowest of them. If it's many times the median, the drive
  held things up.
- **Large files say more about the drive than about the engine.** The SSDs below stall for up to 30 seconds after some
  gigabytes were written. That's why one file is measured with 512 MB. If a result looks bad, wait until the drive is
  idle and repeat it before looking for a cause in the engine. The CPU time (user and system) hardly suffers from this.
- Numbers from different computers can't be compared. If a result is surprising, run the version before it again as well.

## AMD Ryzen 5 7600X

6 cores, 12 threads, with AVX-512. 32 GB of memory, Windows 11 Pro. Drive C is a Crucial BX500 and drive D an Ant Esports
690 Neo, both SATA SSDs. 3.2.0 and 4.0.0 were
measured on 2026-12-23, 4.1.0 on 2026-12-24, and 4.2.0 on 2026-12-27. "Auto" leaves the number of threads to the engine.

### What 4.2.0 changed

Nothing in speed. It only lets programs choose another block size. Encrypting with "Auto" looks slower than with 4.1.0, so
both were run side by side that day: 0.27 s for 4.1.0 and 0.29 s for 4.2.0, with the same CPU time. The drive was slower.

### What 4.1.0 changed

It uses AVX-512 for ChaCha20. That shows in the user CPU time: 30 to 45% less to encrypt 512 MB, and a third less to
decrypt 10 files of 200 MB in a batch. The time on the clock is about the same as with 4.0.0, because the drive and the
system take most of it.

### Decrypt one file of 512 MB

Drive C, 9 runs. Not measured before 4.1.0.

| Version | Threads | Time | MB/s | User CPU | System CPU | Peak memory | Slowest |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4.2.0 | 1 | 0.37 s | 1379 | 0.14 s | 0.22 s | 23 MB | 0.63 s |
| 4.2.0 | 4 | 0.22 s | 2338 | 0.16 s | 0.25 s | 23 MB | 0.32 s |
| 4.2.0 | Auto | 0.17 s | 2952 | 0.19 s | 0.27 s | 23 MB | 0.18 s |
| 4.1.0 | 1 | 0.37 s | 1378 | 0.20 s | 0.17 s | 23 MB | 0.72 s |
| 4.1.0 | 4 | 0.21 s | 2464 | 0.17 s | 0.22 s | 23 MB | 0.40 s |
| 4.1.0 | Auto | 0.17 s | 2985 | 0.19 s | 0.23 s | 23 MB | 0.41 s |

### Decrypt one file of 2 GB

Drive C, 3 runs. The drive stalled during the run of 4.1.0 with 4 threads, so its time says nothing about the engine.
Compare the CPU times. This isn't measured any more, for that reason.

| Version | Threads | Time | MB/s | User CPU | System CPU | Peak memory | Slowest |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4.1.0 | 1 | 2.27 s | 903 | 0.61 s | 0.77 s | 23 MB | 3.49 s |
| 4.1.0 | 4 | 5.13 s | 399 | 0.55 s | 0.91 s | 23 MB | 12.48 s |
| 4.1.0 | Auto | 1.45 s | 1415 | 0.47 s | 1.06 s | 23 MB | 5.10 s |
| 4.0.0 | 1 | 2.02 s | 1014 | 0.72 s | 0.92 s | 23 MB | 13.39 s |
| 4.0.0 | 4 | 1.49 s | 1371 | 0.88 s | 0.84 s | 23 MB | 10.86 s |
| 4.0.0 | Auto | 1.47 s | 1397 | 0.55 s | 1.69 s | 23 MB | 1.94 s |
| 3.2.0 | 1 | 2.79 s | 735 | 1.38 s | 0.84 s | 14 MB | 3.22 s |
| 3.2.0 | 4 | 1.99 s | 1028 | 1.84 s | 0.92 s | 42 MB | 14.05 s |
| 3.2.0 | Auto | 1.96 s | 1047 | 1.81 s | 1.44 s | 75 MB | 2.81 s |

### Encrypt one file of 512 MB

Drive D, 9 runs.

| Version | Threads | Time | MB/s | User CPU | System CPU | Peak memory | Slowest |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4.2.0 | 1 | 0.43 s | 1197 | 0.17 s | 0.17 s | 23 MB | 0.58 s |
| 4.2.0 | 4 | 0.26 s | 1947 | 0.16 s | 0.19 s | 23 MB | 0.72 s |
| 4.2.0 | Auto | 0.29 s | 1770 | 0.16 s | 0.27 s | 23 MB | 0.36 s |
| 4.1.0 | 1 | 0.41 s | 1235 | 0.14 s | 0.22 s | 23 MB | 0.80 s |
| 4.1.0 | 4 | 0.23 s | 2210 | 0.19 s | 0.23 s | 23 MB | 0.42 s |
| 4.1.0 | Auto | 0.19 s | 2686 | 0.12 s | 0.28 s | 23 MB | 0.42 s |
| 4.0.0 | 1 | 0.45 s | 1130 | 0.25 s | 0.20 s | 23 MB | 0.50 s |
| 4.0.0 | 4 | 0.21 s | 2396 | 0.27 s | 0.20 s | 23 MB | 0.25 s |
| 4.0.0 | Auto | 0.18 s | 2846 | 0.22 s | 0.30 s | 23 MB | 0.19 s |
| 3.2.0 | 1 | 0.56 s | 920 | 0.38 s | 0.17 s | 14 MB | 13.84 s |
| 3.2.0 | 4 | 0.28 s | 1806 | 0.48 s | 0.19 s | 42 MB | 0.30 s |
| 3.2.0 | Auto | 0.27 s | 1888 | 0.42 s | 0.34 s | 75 MB | 0.30 s |

### Encrypt one file of 2 GB

Drive D, 4 threads, 8 runs that took turns. Everything was written to the drive, followed by 4 seconds of rest, before
each run. Without that, the stalls of the drive decided the result.

| Version | Time | MB/s | Fastest | Slowest |
| --- | ---: | ---: | ---: | ---: |
| 4.0.0 | 1.19 s | 1728 | 0.73 s | 20.56 s (the first run, right after making the test file) |
| 3.2.0 | 1.52 s | 1352 | 0.95 s | 3.02 s |

### Decrypt 10 files of 200 MB

Drive C, 3 runs. "Batch" is one `enigmatrix-cli batch`. The others are one process for each file, 4 at a time.

| Version | How | Time | MB/s | User CPU | System CPU | Peak memory | Slowest |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4.2.0 | Batch | 0.64 s | 3135 | 0.95 s | 1.20 s | 76 MB | 0.81 s |
| 4.2.0 | Processes, 3 threads each | 0.74 s | 2691 | 1.16 s | 1.38 s | 94 MB | 40.93 s |
| 4.2.0 | Processes, 12 threads each | 0.87 s | 2311 | 1.47 s | 2.19 s | 94 MB | 0.90 s |
| 4.1.0 | Batch | 0.67 s | 2988 | 0.73 s | 1.39 s | 76 MB | 0.87 s |
| 4.1.0 | Processes, 3 threads each | 2.11 s | 950 | 0.95 s | 1.34 s | 94 MB | 7.27 s |
| 4.1.0 | Processes, 12 threads each | 0.86 s | 2327 | 1.47 s | 2.25 s | 94 MB | 0.93 s |
| 4.0.0 | Batch | 0.61 s | 3285 | 1.09 s | 1.89 s | 76 MB | 0.88 s |
| 4.0.0 | Processes, 3 threads each | 0.64 s | 3131 | 1.42 s | 1.55 s | 94 MB | 2.91 s |
| 4.0.0 | Processes, 12 threads each | 0.80 s | 2486 | 1.55 s | 2.45 s | 94 MB | 4.40 s |
| 3.2.0 | Batch | 1.79 s | 1120 | 2.56 s | 1.75 s | 117 MB | 2.08 s |
| 3.2.0 | Processes, 3 threads each | 4.95 s | 404 | 2.20 s | 1.88 s | 133 MB | 7.51 s |
| 3.2.0 | Processes, 12 threads each | 0.94 s | 2138 | 3.22 s | 2.73 s | 282 MB | 1.55 s |

The drive slowed 3.2.0 down here. The same test took it 0.75 s in a batch and 0.91 s with 3 threads each earlier that day.

### Decrypt 200 files of 3 MB

Drive C, 3 runs.

| Version | How | Time | MB/s | User CPU | System CPU | Peak memory | Slowest |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4.2.0 | Batch | 1.48 s | 404 | 4.33 s | 0.67 s | 90 MB | 1.98 s |
| 4.2.0 | Processes, 3 threads each | 3.00 s | 200 | 4.58 s | 2.86 s | 94 MB | 3.75 s |
| 4.2.0 | Processes, 12 threads each | 3.35 s | 179 | 4.33 s | 2.95 s | 94 MB | 9.39 s |
| 4.1.0 | Batch | 1.28 s | 468 | 3.62 s | 1.55 s | 91 MB | 1.34 s |
| 4.1.0 | Processes, 3 threads each | 2.80 s | 214 | 4.34 s | 3.55 s | 94 MB | 3.08 s |
| 4.1.0 | Processes, 12 threads each | 2.83 s | 212 | 4.23 s | 3.86 s | 94 MB | 4.68 s |
| 4.0.0 | Batch | 1.46 s | 412 | 4.12 s | 0.73 s | 90 MB | 1.59 s |
| 4.0.0 | Processes, 3 threads each | 3.56 s | 169 | 4.06 s | 3.20 s | 94 MB | 3.56 s |
| 4.0.0 | Processes, 12 threads each | 2.59 s | 232 | 4.25 s | 3.41 s | 94 MB | 2.81 s |
| 3.2.0 | Batch | 0.63 s | 958 | 1.14 s | 0.47 s | 42 MB | 1.73 s |
| 3.2.0 | Processes, 3 threads each | 1.49 s | 401 | 1.56 s | 1.44 s | 56 MB | 1.57 s |
| 3.2.0 | Processes, 12 threads each | 1.55 s | 387 | 1.34 s | 1.45 s | 56 MB | 2.57 s |

Since 4.0.0 this is slower on purpose. The files were encrypted one by one, so each needs the slow step from password to key,
which makes guessing passwords hard. Files that were encrypted in one batch share it.

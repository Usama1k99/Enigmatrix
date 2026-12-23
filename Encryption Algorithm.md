# Enigmatrix Encryption Algorithm

This describes both file formats. New files use **format 2**. Files from versions up to 3.2.0 have
[format 1](#format-1), which can still be decrypted, and written with `--format 1`.

[Encryption Algorithm Explained](Encryption%20Algorithm%20Explained.md) says the same in simpler words, with the
reasons.

# Format 2

All integers are little-endian. `‖` joins bytes together.

## 1. File layout

| Part | Offset | Size | Contents |
| --- | --- | --- | --- |
| Magic | 0 | 4 bytes | `02 45 4D 58`: the number of the format, then `EMX` |
| Header length | 4 | 2 bytes | Everything up to the first block |
| Flags | 6 | 1 byte | `1` if the file is for the holder of a private RSA key. Otherwise `0` |
| Block size | 7 | 1 byte | As a power of 2, from 12 to 24. `20`, for 1 MiB, in new files |
| Plain size | 8 | 8 bytes | Size of the original file |
| Nonce | 16 | 16 bytes | Random, and different for every file |
| Lock | 32 | 24 bytes, or as long as the RSA key | What it takes to get the master key (section 2.1) |
| Key check | | 16 bytes | Tells whether the key is right |
| Header tag | | 16 bytes | Shows that nobody changed anything above |
| Checksum | | 8 bytes | Shows accidental damage to anything above, without needing the key |
| Blocks | | block size + 16 bytes each | The encrypted data, each block followed by its tag |

With a password, the lock is a random salt (16 bytes), then the memory in KiB (4 bytes) and the passes (4 bytes) for
Argon2id. The header has 96 bytes then. With RSA, the lock is the wrapped master key.

The last block has only as many bytes as are left. There is no padding, and an empty file has no blocks.

## 2. Keys

### 2.1 Master key

The master key `M` has 32 bytes.

- **With a password**, `M = Argon2id(password, salt)`, version 1.3, with one lane and the memory and passes in the
  header. New files use 19 MiB (19,456 KiB) and 2 passes. Files encrypted in one batch may share a salt, but never a nonce.
- **With RSA**, `M` is random. It is wrapped with RSA-OAEP and SHA-256, for the public key. No password is involved.

### 2.2 Keys of the file

Four values come from BLAKE3 in its key derivation mode, over `M ‖ nonce`:

| Value | Context | Size |
| --- | --- | --- |
| Cipher key | `Enigmatrix file format 2, cipher key` | 32 bytes |
| Block tag key | `Enigmatrix file format 2, block tags` | 32 bytes |
| Header tag key | `Enigmatrix file format 2, header tag` | 32 bytes |
| Key check | `Enigmatrix file format 2, key check` | The first 16 of 32 bytes |

## 3. Encrypting a block

For block `i`, counted from 0:

1. `C = ChaCha20(cipher key, i, data)`. This is the cipher of RFC 8439 with 20 rounds and its counter starting at 0. Its
   12-byte nonce is `i` as 8 bytes, then 4 zeros.
2. `tag = BLAKE3(C ‖ i)`, keyed with the block tag key, with `i` as 8 bytes. The first 16 bytes are stored.

The pair of key and nonce never repeats, because every file has its own cipher key and every block its own number.
Blocks don't depend on each other, so they can be processed in any order and at the same time.

## 4. The header's checks

- **Header tag**: the first 16 bytes of BLAKE3 over everything before it, keyed with the header tag key.
- **Checksum**: the first 8 bytes of BLAKE3, without a key, over everything before it.

## 5. Decrypting

These are checked in order, and the first one that fails ends it:

1. The checksum, and that the size of the file is what the plain size and block size give. Otherwise the file is **damaged**.
2. The flags, the block size and the cost of Argon2id. If the checksum is right but one of them is unknown, or asks for more
   than 256 MiB or 16 passes, the file **needs a newer version**.
3. The key check. If it differs, the **password is wrong**.
4. The header tag. If it differs, someone changed the header on purpose, and the file is **damaged**.
5. Each block's tag. If it differs, **that block is damaged**.

No byte of a block is written before its tag is found to be right, and the output only appears once all are. `--force`
skips these checks to save what's left of a damaged file, except that a wrong password still fails.

## 6. What it protects

| | How |
| --- | --- |
| The contents | ChaCha20 with a 256-bit key |
| Against any change, and against moving, removing, adding or exchanging blocks | The tags, which cover the block's number, and use keys that only this file has. The header tag covers the size |
| Against guessing passwords | Argon2id makes each guess take about 17 ms and 19 MB of memory. The salt makes guesses useless for other files |
| Two files with the same password, or two versions of one file | The nonce gives each its own keys, so they have nothing in common |

ChaCha20, BLAKE3, Argon2id and RSA-OAEP are published, widely used and studied by many cryptographers. The way they are
combined here follows common practice (encrypt, then authenticate), but hasn't been reviewed by a cryptographer.

## 7. Limits

- **A short password can still be guessed.** Argon2id slows guessing down, but doesn't make up for a password such as `1234`.
- **The size of the original file is visible.**
- **RSA files don't say who made them.** Anyone can encrypt a file with a public key.
- **RSA isn't safe against large quantum computers**, if these are ever built. Files with a password don't depend on RSA.
- A tag covers 128 bits. The chance that a random change isn't noticed is 1 in 2¹²⁸.

## 8. How it is computed

- **Encrypting and tagging** go in steps of 64 KiB, so that the data is still in the processor's cache for the second.
- **ChaCha20** uses AVX-512, AVX2 or SSE2, whichever is the best that the processor has. The result is the same.
- **The block size** was measured from 64 KiB to 4 MiB. Smaller blocks than 512 KiB are slower on Windows with several
  threads, and larger ones than 1 MiB gain next to nothing for more memory. 1 MiB adds 0.0015% to a file.
- **Memory.** Blocks are transformed in place, one per thread. The 19 MB for the password are needed for a moment
  when opening a file.

# Format 1

The format of versions 2.7.0 to 3.2.0.

## F1.1. File layout

| Part | Size | Contents |
| --- | --- | --- |
| RSA flag | 1 byte | `1` if the key is stored in the file, wrapped with RSA. Otherwise `0` |
| Wrapped key length | 4 bytes, little-endian | Only if the flag is `1` |
| Wrapped key | as above | Only if the flag is `1`. RSA-OAEP with SHA-1 |
| Last block size | 8 bytes, little-endian | File size modulo 1 MiB |
| Blocks | 1 MiB each | The encrypted data. The last block is padded with zeros |

A last block size of `0` means the last block is full, or that the file is empty if there are no blocks.

## F1.2. Key expansion

### F1.2.1 Primary hash

The raw key can have any length. The apps ask for at least 4 characters.

`PH = SHA-512(raw key)`

### F1.2.2 Seeds

`PH` is split into four 128-bit big-endian numbers, `PH1` to `PH4`:

- `Seed 1 = PH1 ⊕ PH3`
- `Seed 2 = PH2 ⊕ PH4`

Each seeds a Mersenne Twister (MT19937) the way Python's `random.Random(seed)` does. `shuffle` and `randint` below
are also Python's.

### F1.2.3 Subkeys

Each block `i`, counted from 0, has its own 1024×1024-byte subkey matrix `K`. It depends only on the key and `i`, so
blocks can be processed in any order:

1. `H0 = SHA-512(SHA-512(PH ‖ raw key ‖ i) ‖ raw key)`, with `i` as 8 bytes, big-endian
2. `H(n+1) = SHA-512(H(n))`
3. `K = (H0 ⊕ H1) ‖ (H1 ⊕ H2) ‖ …`, until it has 1 MiB

## F1.3. Encrypting a block

A block is a 1024×1024 matrix of bytes, row by row. Three operations are applied to it, in an order that
`Seed 1` shuffles. The order is the same for every block of a file.

- **XOR** with `K`.
- **Modular arithmetic**, modulo 256. Either add `K` and subtract its transpose, or subtract `K` and add its transpose.
  `Seed 2` decides.
- **Permutation**. 512 row swaps and 512 column swaps, chosen by `Seed 2`. They are the same for every block.

`Seed 2` is used in this order: row swaps, column swaps, order of adding and subtracting.

Python versions also shuffled whether rows or columns were swapped first. Row swaps and column swaps don't
affect each other, so the result is the same either way.

## F1.4. Decrypting a block

The inverse operations in reverse order. The last block is then cut to its real size.

## F1.5. RSA keys (optional)

The raw key can be wrapped with a public RSA key and stored in the header. The matching private key is then needed to
decrypt the file, and it's enough on its own.

## F1.6. How version 3 computes it

The result is identical, byte for byte. The work is not:

- **Subkeys** took most of the time. Each is a chain of 16,384 hashes that can't be split, but blocks are
  independent. So 4 (AVX2) or 8 (AVX-512) subkeys are computed side by side on each core.
- **Swaps** are worked out once per file, as one row permutation and one column permutation. Applying those moves each
  byte once, instead of doing 1,024 separate swaps per block.
- **XOR and modular arithmetic** are done together in one pass where the order allows it.
- **Memory.** Blocks are transformed in place, 64 rows at a time. Each thread reads, transforms and writes its own
  part of the file, so nothing waits in a queue.

## F1.7. Compatibility

- **2.7.0 and later** share this format.
- **2.6.1 and earlier** derived subkeys in a chain, alternating SHA-512 and BLAKE2b. Later versions can't decrypt
  those files, and nothing in a file tells the two formats apart.
- **Files whose size is an exact multiple of 1 MiB** lost their last 1 MiB when decrypted with 2.7.0. The encrypted
  files are complete, and 2.8.0 and later decrypt them in full.

## F1.8. Limits

- There's no authentication, so a wrong key or a changed file isn't noticed.
- There's no salt or nonce, so files encrypted with the same key share their subkeys. Someone who has one such file
  and its original can work out much about the others.
- The key is hashed once, so short keys can be guessed quickly.

Format 2 fixes all of these.

# Enigmatrix Encryption Algorithm

Sections 1 to 8 describe format 1, which versions 2.7.0 to 3.2.0 write. Section 9 describes format 2, which adds
checks around the same cipher. The first byte tells them apart.

## 1. File layout

| Part | Size | Contents |
| --- | --- | --- |
| RSA flag | 1 byte | `1` if the key is stored in the file, wrapped with RSA. Otherwise `0` |
| Wrapped key length | 4 bytes, little-endian | Only if the flag is `1` |
| Wrapped key | as above | Only if the flag is `1`. RSA-OAEP with SHA-1 |
| Last block size | 8 bytes, little-endian | File size modulo 1 MiB |
| Blocks | 1 MiB each | The encrypted data. The last block is padded with zeros |

A last block size of `0` means the last block is full, or that the file is empty if there are no blocks.

## 2. Key expansion

### 2.1 Primary hash

The raw key can have any length. The apps ask for at least 4 characters.

`PH = SHA-512(raw key)`

### 2.2 Seeds

`PH` is split into four 128-bit big-endian numbers, `PH1` to `PH4`:

- `Seed 1 = PH1 ⊕ PH3`
- `Seed 2 = PH2 ⊕ PH4`

Each seeds a Mersenne Twister (MT19937) the way Python's `random.Random(seed)` does. `shuffle` and `randint` below
are also Python's.

### 2.3 Subkeys

Each block `i`, counted from 0, has its own 1024×1024-byte subkey matrix `K`. It depends only on the key and `i`, so
blocks can be processed in any order:

1. `H0 = SHA-512(SHA-512(PH ‖ raw key ‖ i) ‖ raw key)`, with `i` as 8 bytes, big-endian
2. `H(n+1) = SHA-512(H(n))`
3. `K = (H0 ⊕ H1) ‖ (H1 ⊕ H2) ‖ …`, until it has 1 MiB

## 3. Encrypting a block

A block is a 1024×1024 matrix of bytes, row by row. Three operations are applied to it, in an order that
`Seed 1` shuffles. The order is the same for every block of a file.

- **XOR** with `K`.
- **Modular arithmetic**, modulo 256. Either add `K` and subtract its transpose, or subtract `K` and add its transpose.
  `Seed 2` decides.
- **Permutation**. 512 row swaps and 512 column swaps, chosen by `Seed 2`. They are the same for every block.

`Seed 2` is used in this order: row swaps, column swaps, order of adding and subtracting.

Python versions also shuffled whether rows or columns were swapped first. Row swaps and column swaps don't
affect each other, so the result is the same either way.

## 4. Decrypting a block

The inverse operations in reverse order. The last block is then cut to its real size.

## 5. RSA keys (optional)

The raw key can be wrapped with a public RSA key and stored in the header. The matching private key is then needed to
decrypt the file, and it's enough on its own.

## 6. How version 3 computes it

The result is identical, byte for byte. The work is not:

- **Subkeys** took most of the time. Each is a chain of 16,384 hashes that can't be split, but blocks are
  independent. So 4 (AVX2) or 8 (AVX-512) subkeys are computed side by side on each core.
- **Swaps** are worked out once per file, as one row permutation and one column permutation. Applying those moves each
  byte once, instead of doing 1,024 separate swaps per block.
- **XOR and modular arithmetic** are done together in one pass where the order allows it.
- **Memory.** Blocks are transformed in place, 64 rows at a time. Each thread reads, transforms and writes its own
  part of the file, so nothing waits in a queue.

## 7. Compatibility

- **2.7.0 and later** share this format.
- **2.6.1 and earlier** derived subkeys in a chain, alternating SHA-512 and BLAKE2b. Later versions can't decrypt
  those files, and nothing in a file tells the two formats apart.
- **Files whose size is an exact multiple of 1 MiB** lost their last 1 MiB when decrypted with 2.7.0. The encrypted
  files are complete, and 2.8.0 and later decrypt them in full.

## 8. Limits of format 1

- There's no authentication, so a wrong key or a changed file isn't noticed.
- There's no salt or nonce, so files encrypted with the same key share their subkeys. Someone who has one such file
  and its original can work out much about the others.
- The key is hashed once, so short keys can be guessed quickly.

Only a wrong key can usually be noticed: it turns the zeros that fill the last block into noise. That needs at least 16
of them, so files whose size is a multiple of 1 MiB, or at most 15 bytes less, can't tell.

## 9. Format 2

Integers are little-endian.

| Part | Size | Contents |
| --- | --- | --- |
| Magic | 4 bytes | `02 45 4E 58`: the number of the format, then `ENX` |
| Flags | 1 byte | Bit 0: the password is stored in the file, wrapped with RSA. The others are `0` |
| Plain size | 8 bytes | Size of the original file |
| Salt | 16 bytes | Random. Files encrypted in one batch share it |
| Nonce | 16 bytes | Random, and different for every file |
| Wrapped password | 2 bytes + that many | Its length and itself. Only if bit 0 is set |
| Key check | 16 bytes | Tells whether the password is right |
| Header tag | 16 bytes | Shows that nobody changed anything above |
| Checksum | 8 bytes | Shows accidental damage to anything above, without the password |
| Blocks | 1 MiB + 16 bytes each | The encrypted block, then its tag |

### 9.1 Keys

1. `M = Argon2id(password, salt)`, version 1.3, with 19 MiB of memory (19,456 KiB), 2 passes and 1 lane. 32 bytes.
2. Four values come from BLAKE3 in its key derivation mode, over `M ‖ nonce`. The contexts are
   `Enigmatrix file format 2, cipher key`, and the same with `block tags`, `header tag` and `key check`. The last is
   cut to 16 bytes.
3. The cipher key takes the place of the raw key in sections 2 to 4. The last block is padded with zeros as before.

### 9.2 Checks

- **Block tag**: the first 16 bytes of keyed BLAKE3 over the block's number (8 bytes, from 0) and the encrypted block.
- **Header tag**: the same over everything before it, with the key for the header.
- **Checksum**: the first 8 bytes of BLAKE3, without a key, over everything before it.

They are checked in this order when decrypting:

1. The checksum, and whether the size of the file fits the plain size. If not, the file is damaged.
2. The key check. If it differs, the password is wrong.
3. The header tag. If it differs, someone changed the file on purpose.
4. Each block's tag, before the block is decrypted.

### 9.3 Limits of format 2

- The cipher is still home-made, and hasn't been reviewed by cryptographers. The checks and the hardening of the
  password use standard algorithms.
- The size of the original file can be read without the password.

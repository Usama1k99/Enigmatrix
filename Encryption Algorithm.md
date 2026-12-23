# Enigmatrix Encryption Algorithm

This describes the format as implemented since version 2.7.0. Version 3.0.0 computes the same thing faster.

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
- **2.6.1 and earlier** derived subkeys in a chain, alternating SHA-512 and BLAKE2b. Neither 2.7.0 nor 3.0.0 can
  decrypt those files, and nothing in a file tells the two formats apart.
- **Files whose size is an exact multiple of 1 MiB** were encrypted correctly by the Python versions, but lost their
  last 1 MiB when decrypted. Version 3 decrypts them in full.

## 8. Limits

- There's no authentication, so a wrong key or a changed file isn't noticed.
- There's no salt or nonce, so files encrypted with the same key share their subkeys. Someone who has one such file
  and its original can work out much about the others.
- The key is hashed once, so short keys can be guessed quickly.

Fixing these would need a new version of the format.

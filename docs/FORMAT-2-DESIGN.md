# File format 2: design

**Status: proposal. Nothing here is implemented yet.**

## The problem

Today's format has no check of any kind. A wrong password, a flipped bit and a cut-off
copy all decrypt "successfully" into garbage. Format 2 makes the engine notice each of
these, before it writes a single wrong byte.

## Layout

Integers are little-endian.

| Part | Bytes | Content |
|---|---|---|
| Magic | 4 | `02 45 4E 58` (2, then "ENX") |
| Flags | 1 | bit 0: the password is stored RSA-encrypted; other bits must be 0 |
| Plain size | 8 | exact size of the original file |
| Salt | 16 | random, new for every file |
| RSA part | 2 + n | length and RSA-encrypted password; only if bit 0 is set |
| Key check | 16 | tells a wrong password from a right one |
| Header tag | 16 | proves that everything above is unchanged |
| Blocks | (1 MiB + 16) each | an encrypted block as today, then its 16-byte tag |

It adds 52 bytes per file and 16 bytes per MiB (0.0015%).

## Keys

1. `master = Argon2id(password, salt, 19 MiB, 2 passes)`, 32 bytes. This makes guessing
   passwords slow. It takes about 15 ms per file here.
2. BLAKE3 in key-derivation mode makes four separate values from `master`: the cipher
   key, the tag key, the header key and the key check.
3. The cipher itself does not change. It gets the derived cipher key where it gets the
   password today, so all the speed work stays valid.

Because of the salt, two files with the same password no longer share a key stream.
Today they do, which lets someone who has both files learn things about their contents.

## Checks

- **Block tag:** keyed BLAKE3 over the block number and the encrypted block. The tag key
  is unique to the file, so blocks can't be changed, reordered or swapped between files.
- **Header tag:** keyed BLAKE3 over the header. The plain size is part of it, so a
  shortened or extended file is noticed at once from its size.
- A block is checked **before** it is decrypted.

BLAKE3 runs at 4,000 to 7,500 MB/s per thread on the test machine, against about 1,000
MB/s for the cipher, so checking should cost roughly 15 to 25% more CPU time.

## What the caller sees

| Situation | Noticed | Exit code | JSON `code` |
|---|---|---|---|
| Wrong password | before the first block | 3 | `wrong_password` |
| Damaged, cut off or altered file | at the damaged block, or at once if the size is wrong | 4 | `damaged` (with `block`) |
| Wrong RSA key | before the first block | 5 | `wrong_rsa_key` |
| Stopped by the user | | 130 | `cancelled` |
| Any other error | | 1 | as now |

In every one of these cases no output file appears, and an older one stays as it was.

A successful decryption gains `"verified": true`.

## Files made by existing versions

They still decrypt, with `"verified": false`, because they hold nothing to check against.

One check is possible even so. The end of the last block is filled with zeros, and a wrong
password turns those into noise. The engine can decrypt the last block first and stop
with `wrong_password` in a few milliseconds. That covers every old file, except those
whose size is an exact multiple of 1 MiB or within 15 bytes below one (about 1 in
65,000). For old files this can also mean that the end of the file is damaged; the message will
say so.

`--force` skips the checks and writes what can be decrypted, for rescuing a damaged file.

## Compatibility

| | Opens old files | Opens format 2 |
|---|---|---|
| 3.0.0 and 3.1.0, and everything built on them | yes | **no**: "This file wasn't encrypted with Enigmatrix, or it's damaged" |
| New version | yes | yes |

3.0.0 refuses the new files cleanly, because it only accepts 0 or 1 as the first byte. It
can't mistake one for an old file.

New files would use format 2 by default. `--format 1` writes the old one, for files that
have to open in an app that isn't updated yet. The Encryptify website, the mpv script and
Enveil each carry their own copy of the engine, so each needs the new version before it
can open format 2 files.

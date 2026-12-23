# File format 2: design

**Status: implemented on the `core-engine` branch, not released yet.** The exact format is in section 9 of
[Encryption Algorithm](../Encryption%20Algorithm.md). [What changed](#what-changed-while-building-it) while building it
is at the end.

## The problem

Format 1 has no check of any kind. A wrong password, a flipped bit and a cut-off
copy all decrypt "successfully" into garbage. Format 2 makes the engine notice each of
these, before it writes a single wrong byte.

## Layout

Integers are little-endian.

| Part | Bytes | Content |
|---|---|---|
| Magic | 4 | `02 45 4E 58` (2, then "ENX") |
| Flags | 1 | bit 0: the password is stored RSA-encrypted; other bits must be 0 |
| Plain size | 8 | exact size of the original file |
| Salt | 16 | random; files encrypted in one batch share it |
| Nonce | 16 | random, new for every file |
| RSA part | 2 + n | length and RSA-encrypted password; only if bit 0 is set |
| Key check | 16 | tells a wrong password from a right one |
| Header tag | 16 | proves that everything above is unchanged |
| Checksum | 8 | shows accidental damage to the header without the password |
| Blocks | (1 MiB + 16) each | an encrypted block as today, then its 16-byte tag |

It adds 76 bytes per file and 16 bytes per MiB (0.0015%).

## Keys

1. `master = Argon2id(password, salt, 19 MiB, 2 passes)`, 32 bytes. This makes guessing
   passwords slow. It takes about 17 ms per file here.
2. BLAKE3 in key-derivation mode makes four separate values from `master` and the nonce: the cipher
   key, the tag key, the header key and the key check.
3. The cipher itself does not change. It gets the derived cipher key where it gets the
   password today, so all the speed work stays valid.

Because of the nonce, two files with the same password no longer share a key stream.
In format 1 they do, which lets someone who has both files learn things about their contents.

## Checks

- **Block tag:** keyed BLAKE3 over the block number and the encrypted block. The tag key
  is unique to the file, so blocks can't be changed, reordered or swapped between files.
- **Header tag:** keyed BLAKE3 over the header. The plain size is part of it, so a
  shortened or extended file is noticed at once from its size.
- A block is checked **before** it is decrypted.

BLAKE3 runs at 4,000 to 7,500 MB/s per thread on the test machine, against about 1,000
MB/s for the cipher. Measured, checking costs about 20 to 30% more CPU time.

## What the caller sees

| Situation | Noticed | Exit code | JSON `code` |
|---|---|---|---|
| Wrong password | before the first block | 3 | `wrong_password` |
| Damaged, cut off or altered file | at the damaged block, or at once if the size is wrong | 4 | `damaged` (with `block`) |
| Wrong RSA key | before the first block | 5 | `wrong_rsa_key` |
| Stopped by the user | | 130 | `cancelled` |
| Any other error | | 1 | as now |

In every one of these cases no output file appears, and an older one stays as it was.

A successful decryption gains `"verified": true`. A batch reports the same `code`, `block` and `verified` for each file,
but its own exit code stays 0, 1 or 130.

## Files made by existing versions

They still decrypt, with `"verified": false`, because they hold nothing to check against.

One check is possible even so. The end of the last block is filled with zeros, and a wrong
password turns those into noise. The engine can decrypt the last block first and stop
with `wrong_password` in a few milliseconds. That covers every old file, except those
whose size is an exact multiple of 1 MiB or within 15 bytes below one (about 1 in
65,000). For old files this can also mean that the end of the file is damaged; the message will
say so.

`--force` skips the checks and writes what can be decrypted, for rescuing a damaged file. The result then has
`"verified": false` and, for format 2, `damaged_blocks`. A changed byte costs only itself, and the rest of the file is right.
A password that is certainly wrong still fails, as there would be nothing to save.

## Compatibility

| | Opens old files | Opens format 2 |
|---|---|---|
| 3.0.0 to 3.2.0, and everything built on them | yes | **no**: "This file wasn't encrypted with Enigmatrix, or it's damaged" |
| New version | yes | yes |

3.0.0 refuses the new files cleanly, because it only accepts 0 or 1 as the first byte. It
can't mistake one for an old file.

New files use format 2 by default. `--format 1` writes the old one, for files that
have to open in an app that isn't updated yet. The Encryptify website, the mpv script and
Enveil each carry their own copy of the engine, so each needs the new version before it
can open format 2 files.

## What changed while building it

- **A nonce next to the salt.** Making a key from a password takes 17 ms. With a salt per file, encrypting 200 small files
  would spend more time on that than on the files. Files encrypted together now share the salt and its result, and the
  nonce still gives each its own keys.
- **A checksum of the header.** Without it, a damaged salt looks exactly like a wrong password. Now a damaged header
  is reported as damage.
- **`needs_newer_version`** is a new error, for files from a later format or with flags this version doesn't know.
- **Opening files takes 19 MB of memory for a moment**, up to four at a time. So `--max-memory` can't go below about 24 MB
  any more. It was 8 MB.

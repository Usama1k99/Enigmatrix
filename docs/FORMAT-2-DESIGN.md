# File format 2: design

**Status: implemented on the `core-engine` branch, not released yet.** The exact format is in
[Encryption Algorithm](../Encryption%20Algorithm.md), and [a simpler explanation](../Encryption%20Algorithm%20Explained.md)
is next to it. This is about the decisions. [What changed](#what-changed-since-the-first-design) since the first design is at the end.

## The problem

Format 1 has no check of any kind. A wrong password, a flipped bit and a cut-off
copy all decrypt "successfully" into garbage. Files with the same password share their subkeys, passwords can be guessed
fast, and a 1-byte file becomes 1 MiB. Format 2 fixes all of these.

## Decisions

| Part | Choice | Why |
|---|---|---|
| Cipher | ChaCha20 | Published and studied since 2008. As fast on phones and in browsers as their processors allow, without special instructions |
| | not AES-256-CTR | Faster on processors with AES instructions (5,000 against 2,150 MB/s per thread here), but very slow in browsers and without those |
| | not the matrix cipher | It needs full blocks of 1 MiB, is slower, and nobody can say how strong it is. It stays for format 1 |
| Tags | Keyed BLAKE3, 16 bytes | 6,000 MB/s per thread here, and already needed for the keys |
| Password | Argon2id, 19 MiB, 2 passes | What OWASP recommends. The header holds both numbers, so that they can go up later without a new format |
| RSA | Wraps a random key | The password isn't given away, and can't be guessed. OAEP uses SHA-256 now |
| Block size | 1 MiB | Measured from 64 KiB to 4 MiB. The header holds it, so that it can change too |
| Padding | None | The tags find wrong passwords and damage, so nothing has to be filled up |

It adds 96 bytes per file and 16 bytes per MiB (0.0015%).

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

## What changed since the first design

- **ChaCha20 instead of the matrix cipher.** The first design kept the cipher, to change as little as possible. As old
  versions can't open the new files anyway, that gained nothing.
- **No padding**, a random key for RSA files, and the cost of Argon2id and the block size in the header.
- **A nonce next to the salt.** Making a key from a password takes about 17 ms. With a salt per file, encrypting 200 small files
  would spend more time on that than on the files. Files encrypted together now share the salt and its result, and the
  nonce still gives each its own keys.
- **A checksum of the header.** Without it, a damaged salt looks exactly like a wrong password. Now a damaged header
  is reported as damage.
- **`needs_newer_version`** is a new error, for files from a later format or with flags this version doesn't know.
- **Opening files takes 19 MB of memory for a moment**, up to four at a time. So `--max-memory` can't go below about 24 MB
  any more. It was 8 MB.

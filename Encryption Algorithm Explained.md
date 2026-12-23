# The Algorithm, Explained

This explains the new Enigmatrix format to someone who knows the original one: SHA-512, shuffles seeded from the key, the
1024×1024 matrix, XOR, adding and subtracting the subkey and its transpose, row and column swaps.
[Encryption Algorithm](Encryption%20Algorithm.md) has the exact details.

## The short version

| Step | Original (format 1) | New (format 2) |
| --- | --- | --- |
| Password → key | One SHA-512 | Argon2id: slow on purpose |
| Same password, two files | Same subkeys | New random keys for every file |
| Scrambling the data | XOR, modular arithmetic, row and column swaps | XOR with a ChaCha20 stream |
| Last block | Filled up to 1 MiB | Keeps its real size |
| Wrong password | Gives garbage | "Wrong password", at once |
| Damaged or changed file | Gives garbage | "Damaged, at block 7" |
| RSA | Locks up your password | Locks up a random key |
| A 1-byte file becomes | 1 MiB | 113 bytes |

One idea from your design carries over whole: **a key and a block number give a stream of random-looking bytes, and that
stream is mixed into the block.** That is what made every block independent and the engine easy to run on many cores.

## What was wrong with the original

The matrix steps weren't careless. The weak spots were mostly around them.

### 1. Every file with the same password got the same subkeys

`K` depended on only the password and the block number. So the first block of every file was mixed with exactly the same `K`,
and shuffled in exactly the same way.

You can see it. Take a 3 MB file, change 3 bytes, and encrypt both versions with the same password. How many bytes of the
encrypted files differ?

| | Bytes that differ |
| --- | --- |
| Format 1 | **3** |
| Format 2 | 3,133,575 (all but the few that are equal by chance) |

Someone who sees both files knows how much you changed, without knowing the password. If they also have one of the
originals, they can work out much of the others.

### 2. Passwords could be guessed very fast

One SHA-512 takes well under a millionth of a second. A graphics card tries billions of passwords per second.

### 3. Nothing noticed mistakes

Decryption always "worked". A wrong password, a flipped bit or half a download all gave a file of garbage, and no error.

### 4. The matrix needed a full matrix

Swapping rows and columns only works on a complete 1024×1024 block. So the last block was filled up with zeros, and a
1-byte file took 1 MiB.

## The new algorithm, step by step

### Step 1: password → master key

```text
master = Argon2id(password, salt)
```

SHA-512 is built to be fast. **Argon2id is built to be slow**, and to need a lot of memory: 19 MB for about 17 ms. You do
that once per file and don't notice. Someone who tries a billion passwords has to do it a billion times, and a graphics
card can't run thousands at once, because each needs its own 19 MB.

The **salt** is 16 random bytes, stored openly in the file. Because of it, nobody can prepare one big table of
"password → key" in advance and use it on every file.

### Step 2: master key → the file's own keys

```text
cipher key     = BLAKE3("... cipher key",  master + nonce)
block tag key  = BLAKE3("... block tags",  master + nonce)
header tag key = BLAKE3("... header tag",  master + nonce)
key check      = BLAKE3("... key check",   master + nonce)
```

BLAKE3 is a hash like SHA-512, but several times faster. The **nonce** is another 16 random bytes, new for every file. It
is what fixes problem 1: same password, same contents, and still completely different keys.

You did something similar when you made `Seed 1` and `Seed 2` from one hash. The rule behind both is to never use
one key for two jobs.

The **key check** is stored in the file. When you decrypt, the engine computes it again from your password. If it doesn't
match, the password is wrong, and it says so before touching the data. It gives nothing away, because a hash
can't be run backwards.

### Step 3: encrypt each block

```text
stream    = ChaCha20(cipher key, block number)
encrypted = data XOR stream
```

This takes the place of `K` and of all the matrix steps. In format 1, `K` was a chain of 16,384 SHA-512 hashes. ChaCha20
makes the same kind of stream, much faster.

Inside, it has a small matrix too. It puts the key, the block number and a counter in a **4×4 matrix of 32-bit numbers**
and stirs it 20 times. Each round uses three operations, two of which you used yourself:

```python
def quarter_round(a, b, c, d):            # on 32-bit numbers
    a += b;  d ^= a;  d = rotate(d, 16)   # add (modulo 2**32), XOR, rotate
    c += d;  b ^= c;  b = rotate(b, 12)
    a += b;  d ^= a;  d = rotate(d, 8)
    c += d;  b ^= c;  b = rotate(b, 7)
```

First on the four columns, then on the four diagonals, and again. After 20 rounds, each bit of the key has affected every
bit of the matrix. The starting matrix is added to the result, so that it can't be run backwards, and that gives 64 bytes
of the stream. Then the counter goes up by one for the next 64.

**Where did the swaps and the arithmetic go?** They aren't needed. If the stream can't be told from random bytes, then XOR
with it already hides everything; that is proven. Shuffling the result adds work and no safety. If the
stream *could* be predicted, shuffling wouldn't save it for long. So all the effort goes into the stream.

**Why not keep our own cipher and make it better?** Because nobody can judge their own cipher. Ciphers that experts were sure of
have been broken many times. ChaCha20 has been attacked by the best cryptographers since 2008, and the best published
attacks reach about 7 of its 20 rounds. It protects a large part of the web's traffic, in TLS, as well as WireGuard and SSH.
A home-made cipher may be fine, but no one could ever know.

### Step 4: a tag for each block

```text
tag = first 16 bytes of BLAKE3(encrypted block + block number, with the block tag key)
```

A tag is a **fingerprint that only someone with the key can make**. When decrypting, the engine makes it again and compares:

- One bit changed: the tag doesn't match.
- Two blocks exchanged: the block number doesn't match.
- A block taken from another file: that file had another tag key.

This matters more than it seems. XOR has a weakness: if someone flips a bit of the encrypted file, exactly that bit
flips in the result. Without tags, they could change a file without being able to read it. With tags, that is noticed, and
nothing is written.

### Step 5: the header

The header holds the size, the salt, the nonce and so on. It has two checks of its own:

- A **checksum**, which anyone can compute. It finds accidents. Without it, a damaged salt would look just like a wrong
  password, and you'd search for a typo that isn't there.
- A **tag**, which needs the key. It finds changes made on purpose. The size is covered too, so nobody can cut blocks off
  the end.

## With an RSA key

RSA can only encrypt something small, so it never encrypts the file itself.

- **Before:** the file was encrypted with your password, and RSA locked up the password. The other person could read your
  password, and anyone who guessed it didn't need the RSA key.
- **Now:** the file gets a random 32-byte key that is used once, and RSA locks up that. There is no password to guess or to leak.

## All of it in Python

This makes real `.emx` files that Enigmatrix opens. It needs `pip install argon2-cffi blake3 pycryptodome`.

```python
import os
from argon2.low_level import Type, hash_secret_raw
from blake3 import blake3
from Crypto.Cipher import ChaCha20

MIB = 1 << 20

def number(value, size):
    return value.to_bytes(size, "little")

def encrypt(data: bytes, password: str) -> bytes:
    # Step 1: password -> master key
    salt, nonce = os.urandom(16), os.urandom(16)
    master = hash_secret_raw(password.encode(), salt, time_cost=2, memory_cost=19456, parallelism=1,
                             hash_len=32, type=Type.ID)

    # Step 2: master key -> the file's own keys
    def derive(purpose):
        return blake3(master + nonce, derive_key_context=f"Enigmatrix file format 2, {purpose}").digest()

    cipher_key, block_key, header_key = derive("cipher key"), derive("block tags"), derive("header tag")
    key_check = derive("key check")[:16]

    # Step 5: the header
    header = b"\x02EMX" + number(96, 2) + number(0, 1) + number(20, 1)    # its length, flags, block size 2**20
    header += number(len(data), 8) + nonce + salt + number(19456, 4) + number(2, 4) + key_check
    header += blake3(header, key=header_key).digest()[:16]
    header += blake3(header).digest()[:8]

    # Steps 3 and 4: the blocks and their tags
    out = [header]
    for i in range(0, len(data), MIB):
        index = number(i // MIB, 8)
        block = ChaCha20.new(key=cipher_key, nonce=index + bytes(4)).encrypt(data[i:i + MIB])
        out += [block, blake3(block + index, key=block_key).digest()[:16]]
    return b"".join(out)
```

## Is it faster too?

Yes. Making the stream was the slow part of format 1, and ChaCha20 does it much faster. That more than pays for the tags,
and there are no 1 MiB subkeys to keep in memory. The [changelog](CHANGELOG.md) has the numbers.

## What it can't do

- **A short password stays a weak password.** Argon2id makes guessing thousands of times slower, but `1234` is among
  the first guesses. One more random character helps more than any setting. Four or five random words are good.
- **The size of your file is visible**, though not its contents or its name.
- **A forgotten password is gone.** There's no back door.
- The building blocks are well tested, and combined in the usual way. Still, **no cryptographer has reviewed Enigmatrix itself.**

## Words

| Word | Meaning |
| --- | --- |
| Salt | Random bytes mixed into a password, so that equal passwords give different keys |
| Nonce | A "number used once", so that nothing is ever encrypted twice with the same keys |
| Tag | A fingerprint that needs a key to make |
| Stream cipher | Makes endless random-looking bytes from a key, to XOR with the data |
| Key derivation | Making several independent keys from one |
| Block | 1 MiB of the file. Each can be encrypted and checked on its own |

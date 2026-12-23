"""Files must come back from encryption unchanged, whatever their size.

Run from src/:  python -m unittest discover tests
"""
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import encryptor  # noqa: E402
from cfg import BLOCK_SIZE  # noqa: E402


class RoundTripTests(unittest.TestCase):
    def test_sizes_around_whole_blocks(self):
        sizes = [0, 1, BLOCK_SIZE - 1, BLOCK_SIZE, BLOCK_SIZE + 1, 2 * BLOCK_SIZE, 3 * BLOCK_SIZE]
        with tempfile.TemporaryDirectory() as folder:
            plain, encrypted, back = (os.path.join(folder, n) for n in ("plain", "encrypted", "back"))
            for size in sizes:
                with self.subTest(size=size):
                    data = os.urandom(size)
                    with open(plain, "wb") as f:
                        f.write(data)
                    encryptor.encrypt_file(plain, encrypted, b"test key", cores=2)
                    encryptor.decrypt_file(encrypted, back, b"test key", cores=2)
                    with open(back, "rb") as f:
                        self.assertTrue(f.read() == data, "decrypted file differs")


if __name__ == "__main__":
    unittest.main()
